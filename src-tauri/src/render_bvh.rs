//! Median-split, threaded BVHs. A miss jumps over the whole subtree.
use crate::mesh::Face;
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;

type Point = [f32; 3];
type Matrix = [[f32; 4]; 4];
pub type Triangle = [[f32; 4]; 3];

#[derive(Clone, Copy)]
struct Bounds {
    min: Point,
    max: Point,
}

impl Bounds {
    fn points(points: impl IntoIterator<Item = Point>) -> Self {
        let mut bound = Self {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for point in points {
            for (axis, value) in point.into_iter().enumerate() {
                bound.min[axis] = bound.min[axis].min(value);
                bound.max[axis] = bound.max[axis].max(value);
            }
        }
        bound
    }
    fn transformed(self, matrix: Matrix) -> Self {
        Self::points((0..8).map(|corner| {
            crate::renderer::world_point(
                matrix,
                std::array::from_fn(|axis| {
                    if corner & (1 << axis) == 0 {
                        self.min[axis]
                    } else {
                        self.max[axis]
                    }
                }),
            )
        }))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Node {
    min: [f32; 4],
    max: [f32; 4],
    links: [u32; 4], // escape, primitive index, leaf, padding
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Instance {
    inverse: [[f32; 4]; 3],
    material: [f32; 4],
    optics: [f32; 4],
    layer: [f32; 4],
    layer_roughness: [f32; 4],
    scattering: [f32; 4],
    span: [u32; 4], // root and exclusive end
}

#[derive(Default)]
pub struct Acceleration {
    pub nodes: Vec<Node>,
    pub triangles: Vec<Triangle>,
    pub instances: Vec<Instance>,
    pub scene_end: u32,
    pub shape_count: usize,
}

struct Shape {
    bounds: Bounds,
    start: u32,
    end: u32,
}

impl Acceleration {
    pub fn build<'a>(
        inputs: impl Iterator<
            Item = (
                &'a [Face],
                Matrix,
                [f32; 4],
                f32,
                [f32; 4],
                [f32; 4],
                [f32; 3],
                [f32; 4],
            ),
        >,
    ) -> Result<Self, String> {
        let inputs: Vec<_> = inputs.collect();
        if inputs.is_empty() {
            return Ok(Self {
                nodes: vec![Node::zeroed()],
                triangles: vec![[[0.; 4]; 3]],
                instances: vec![Instance::zeroed()],
                ..Self::default()
            });
        }
        if inputs.len() > 10_000 {
            return Err("GPU reference instance limit exceeded".into());
        }
        let mut output = Self::default();
        let mut shapes: HashMap<usize, Shape> = HashMap::new();
        let mut placement = Vec::with_capacity(inputs.len());
        // Reserve the contiguous prefix for the top-level tree.
        output.nodes.resize(inputs.len() * 2 - 1, Node::zeroed());
        output.scene_end = output.nodes.len() as u32;
        for (faces, matrix, material, roughness, optics, layer, widths, scattering) in inputs {
            let key = faces.as_ptr() as usize;
            if let std::collections::hash_map::Entry::Vacant(entry) = shapes.entry(key) {
                if faces.is_empty() || output.triangles.len() + faces.len() > 100_000 {
                    return Err("GPU reference geometry limit exceeded".into());
                }
                let first = output.triangles.len() as u32;
                let mut leaves: Vec<_> = faces
                    .iter()
                    .enumerate()
                    .map(|(index, face)| (Bounds::points(*face), first + index as u32))
                    .collect();
                let start = output.nodes.len() as u32;
                let bounds = build(&mut leaves, &mut output.nodes);
                output
                    .triangles
                    .extend(faces.iter().map(|face| face.map(padded)));
                entry.insert(Shape {
                    bounds,
                    start,
                    end: output.nodes.len() as u32,
                });
            }
            let shape = &shapes[&key];
            placement.push((
                shape.bounds.transformed(matrix),
                output.instances.len() as u32,
            ));
            output.instances.push(Instance {
                inverse: inverse_rows(matrix)?,
                material,
                optics,
                layer,
                layer_roughness: [widths[0], widths[1], widths[2], 0.],
                scattering,
                span: [shape.start, shape.end, roughness.to_bits(), 0],
            });
        }
        let mut top = Vec::with_capacity(output.scene_end as usize);
        build(&mut placement, &mut top);
        output.nodes[..top.len()].copy_from_slice(&top);
        output.shape_count = shapes.len();
        Ok(output)
    }
}

fn build(leaves: &mut [(Bounds, u32)], nodes: &mut Vec<Node>) -> Bounds {
    let bounds = Bounds::points(leaves.iter().flat_map(|(bound, _)| [bound.min, bound.max]));
    let slot = nodes.len();
    let (primitive, leaf) = if leaves.len() == 1 {
        (leaves[0].1, 1)
    } else {
        (0, 0)
    };
    nodes.push(Node {
        min: padded(bounds.min),
        max: padded(bounds.max),
        links: [0, primitive, leaf, 0],
    });
    if leaf == 0 {
        let axis = (0..3)
            .max_by(|&a, &b| {
                (bounds.max[a] - bounds.min[a]).total_cmp(&(bounds.max[b] - bounds.min[b]))
            })
            .unwrap();
        let middle = leaves.len() / 2;
        leaves.select_nth_unstable_by(middle, |(a, ia), (b, ib)| {
            (a.min[axis] + a.max[axis])
                .total_cmp(&(b.min[axis] + b.max[axis]))
                .then(ia.cmp(ib))
        });
        let (left, right) = leaves.split_at_mut(middle);
        build(left, nodes);
        build(right, nodes);
    }
    nodes[slot].links[0] = nodes.len() as u32;
    bounds
}

fn padded(value: Point) -> [f32; 4] {
    [value[0], value[1], value[2], 0.]
}

fn inverse_rows(matrix: Matrix) -> Result<[[f32; 4]; 3], String> {
    let vector = |i: usize| [matrix[i][0], matrix[i][1], matrix[i][2]];
    let [a, b, c, translation] = [vector(0), vector(1), vector(2), vector(3)];
    let cross = |u: Point, v: Point| {
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    };
    let dot = |u: Point, v: Point| u.into_iter().zip(v).map(|(x, y)| x * y).sum::<f32>();
    let rows = [cross(b, c), cross(c, a), cross(a, b)];
    let determinant = dot(a, rows[0]);
    if determinant == 0. || !determinant.is_finite() {
        return Err("GPU reference requires invertible transforms".into());
    }
    let inverse = rows.map(|row| {
        let row = row.map(|v| v / determinant);
        [row[0], row[1], row[2], -dot(row, translation)]
    });
    if inverse.iter().flatten().any(|v| !v.is_finite()) {
        return Err("GPU reference transform exceeds numeric limits".into());
    }
    Ok(inverse)
}

pub(crate) struct CpuTree {
    nodes: Vec<Node>,
    faces: Vec<(Face, usize)>,
}

impl CpuTree {
    pub fn new(faces: Vec<(Face, usize)>) -> Self {
        let mut leaves: Vec<_> = faces
            .iter()
            .enumerate()
            .map(|(index, (face, _))| (Bounds::points(*face), index as u32))
            .collect();
        let mut nodes = Vec::with_capacity(faces.len() * 2);
        if !leaves.is_empty() {
            build(&mut leaves, &mut nodes);
        }
        Self { nodes, faces }
    }

    pub fn trace(
        &self,
        origin: Point,
        direction: Point,
        mut limit: f32,
        mut intersect: impl FnMut(Face, usize) -> f32,
    ) {
        let mut cursor = 0;
        while let Some(node) = self.nodes.get(cursor) {
            let mut near = 0f32;
            let mut far = limit;
            let overlaps = (0..3).all(|axis| {
                let low = node.min[axis] - origin[axis];
                let high = node.max[axis] - origin[axis];
                if direction[axis] == 0. {
                    return low <= 0. && high >= 0.;
                }
                let a = low / direction[axis];
                let b = high / direction[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
                near <= far
            });
            if !overlaps {
                cursor = node.links[0] as usize;
                continue;
            }
            if node.links[2] != 0 {
                let (face, instance) = self.faces[node.links[1] as usize];
                limit = intersect(face, instance);
            }
            cursor += 1;
        }
    }
}
