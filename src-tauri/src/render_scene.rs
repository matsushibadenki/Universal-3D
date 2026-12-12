//! Versioned render inputs. Positions are in scene units and RGB is scene-linear sRGB.
use crate::document::Editor;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub base_color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub power_watts: f32,
    #[serde(default)]
    pub group: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<Rectangle>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rectangle {
    pub width: f32,
    pub height: f32,
    pub normal: [f32; 3],
}

impl Rectangle {
    fn axes(&self) -> ([f32; 3], [f32; 3]) {
        let normal = normalize(self.normal);
        let helper = if normal[1].abs() < 0.999 {
            [0., 1., 0.]
        } else {
            [1., 0., 0.]
        };
        let u = normalize(cross(helper, normal));
        let v = cross(normal, u);
        (u.map(|x| x * self.width), v.map(|x| x * self.height))
    }

    fn validate(&self) -> bool {
        (0.001..=10_000.).contains(&self.width)
            && (0.001..=10_000.).contains(&self.height)
            && self.normal.iter().all(|x| (-1e6..=1e6).contains(x))
            && dot(self.normal, self.normal) >= 1e-12
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderCamera {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub vertical_fov_degrees: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderSettings {
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    #[serde(default = "adaptive_default")]
    pub adaptive_sampling: bool,
    pub camera_id: Option<u32>,
    pub meters_per_unit: f32,
}

fn adaptive_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderConfiguration {
    pub materials: BTreeMap<u32, Material>,
    pub lights: BTreeMap<u32, Light>,
    pub cameras: BTreeMap<u32, RenderCamera>,
    pub assignments: BTreeMap<u64, u32>,
    pub settings: RenderSettings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<crate::hdr::Environment>,
}

impl Default for RenderConfiguration {
    fn default() -> Self {
        Self {
            materials: BTreeMap::new(),
            lights: BTreeMap::new(),
            cameras: BTreeMap::new(),
            assignments: BTreeMap::new(),
            environment: None,
            settings: RenderSettings {
                width: 1280,
                height: 720,
                samples: 32,
                adaptive_sampling: adaptive_default(),
                camera_id: None,
                meters_per_unit: 1.,
            },
        }
    }
}

impl RenderConfiguration {
    pub fn validate(&self, has_object: impl Fn(u64) -> bool) -> Result<(), String> {
        let settings = &self.settings;
        let unit = |v: f32| (0. ..=1.).contains(&v);
        let point = |xyz: [f32; 3]| xyz.into_iter().all(|v| (-1e6..=1e6).contains(&v));
        let valid = self.materials.len() <= 4096
            && self
                .environment
                .as_ref()
                .is_none_or(crate::hdr::Environment::validate)
            && self.lights.len() <= 1024
            && self.cameras.len() <= 256
            && self.assignments.len() <= 10_000
            && (1..=8192).contains(&settings.width)
            && (1..=8192).contains(&settings.height)
            && u64::from(settings.width) * u64::from(settings.height) <= 16_777_216
            && (1..=65_536).contains(&settings.samples)
            && (1e-6..=1e6).contains(&settings.meters_per_unit)
            && settings
                .camera_id
                .is_none_or(|id| self.cameras.contains_key(&id))
            && self.assignments.iter().all(|(&object, material)| {
                has_object(object) && self.materials.contains_key(material)
            })
            && self.materials.iter().all(|(&id, m)| {
                id != 0
                    && m.base_color.into_iter().all(unit)
                    && unit(m.roughness)
                    && unit(m.metallic)
            })
            && self.lights.iter().all(|(&id, l)| {
                id != 0
                    && point(l.position)
                    && l.color.into_iter().all(unit)
                    && (0. ..=1e9).contains(&l.power_watts)
                    && l.group < 4
                    && l.area.as_ref().is_none_or(Rectangle::validate)
            })
            && self.cameras.iter().all(|(&id, c)| {
                id != 0
                    && point(c.position)
                    && point(c.target)
                    && c.position != c.target
                    && (1. ..=179.).contains(&c.vertical_fov_degrees)
            });
        valid.then_some(()).ok_or_else(|| {
            "Invalid render configuration / 描画設定が不正です / 渲染设置无效".into()
        })
    }
}

#[derive(Clone, Serialize)]
pub struct RenderSceneInfo {
    pub revision: u64,
    pub document_epoch: u64,
    pub content_revision: u64,
    pub instance_count: usize,
    pub triangles: usize,
    pub configuration: Arc<RenderConfiguration>,
}

pub(crate) type GpuParams = [[f32; 4]; 77];

enum Geometry {
    Primitive(&'static [crate::mesh::Face]),
    Mesh(Arc<crate::mesh::Mesh>),
}

impl Geometry {
    fn faces(&self) -> &[crate::mesh::Face] {
        match self {
            Self::Primitive(faces) => faces,
            Self::Mesh(asset) => &asset.triangles,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobChange {
    Document,
    Geometry,
    Placement,
    Materials,
    Lights,
    Environment,
    Camera,
    Output,
    Sampling,
    Units,
}

impl Geometry {
    fn same_asset(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Primitive(a), Self::Primitive(b)) => std::ptr::eq(*a, *b),
            (Self::Mesh(a), Self::Mesh(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

struct Instance {
    id: (u64, bool),
    geometry: Geometry,
    model: [[f32; 4]; 4],
    material: Option<u32>,
}

pub struct RenderScene {
    info: RenderSceneInfo,
    instances: Vec<Instance>,
    indirect: bool,
}

impl RenderScene {
    pub fn capture(editor: &Editor) -> Self {
        let configuration = editor.document.render.clone();
        let mut instances = Vec::new();
        let mut triangles = 0;
        for object in editor
            .document
            .objects
            .iter()
            .filter(|object| object.evaluated_visibility())
        {
            for index in 0..=usize::from(object.evaluated_mirror()) {
                let geometry = editor.document.evaluated_mesh(object).map_or_else(
                    || Geometry::Primitive(crate::renderer::geometry(&object.kind)),
                    |mesh| Geometry::Mesh(mesh.clone()),
                );
                triangles += geometry.faces().len();
                instances.push(Instance {
                    id: (object.id, index != 0),
                    geometry,
                    model: crate::renderer::model_matrix(object, index != 0),
                    material: configuration.assignments.get(&object.id).copied(),
                });
            }
        }
        Self {
            info: RenderSceneInfo {
                revision: editor.revision,
                document_epoch: editor.document_epoch,
                content_revision: editor.content_revision,
                instance_count: instances.len(),
                triangles,
                configuration,
            },
            instances,
            indirect: true,
        }
    }

    pub fn into_info(self) -> RenderSceneInfo {
        self.info
    }

    pub fn changes_from(&self, previous: &Self) -> Vec<JobChange> {
        use JobChange::*;
        if self.info.document_epoch != previous.info.document_epoch {
            return vec![Document];
        }
        let mut changes = Vec::new();
        let a = &previous.info.configuration;
        let b = &self.info.configuration;
        let old: BTreeMap<_, _> = previous.instances.iter().map(|i| (i.id, i)).collect();
        let topology_changed = previous.instances.len() != self.instances.len()
            || self
                .instances
                .iter()
                .zip(&previous.instances)
                .any(|(new, old)| new.id != old.id);
        if topology_changed
            || self.instances.iter().any(|i| {
                old.get(&i.id)
                    .is_some_and(|prior| !i.geometry.same_asset(&prior.geometry))
            })
        {
            changes.push(Geometry);
        }
        if self
            .instances
            .iter()
            .any(|i| old.get(&i.id).is_some_and(|prior| i.model != prior.model))
        {
            changes.push(Placement);
        }
        if a.materials != b.materials || a.assignments != b.assignments {
            changes.push(Materials);
        }
        if a.lights != b.lights {
            changes.push(Lights);
        }
        if a.environment != b.environment {
            changes.push(Environment);
        }
        let active = |config: &RenderConfiguration| {
            config
                .settings
                .camera_id
                .and_then(|id| config.cameras.get(&id).cloned())
        };
        if a.settings.camera_id != b.settings.camera_id || active(a) != active(b) {
            changes.push(Camera);
        }
        if (a.settings.width, a.settings.height) != (b.settings.width, b.settings.height) {
            changes.push(Output);
        }
        if a.settings.samples != b.settings.samples
            || a.settings.adaptive_sampling != b.settings.adaptive_sampling
        {
            changes.push(Sampling);
        }
        if a.settings.meters_per_unit != b.settings.meters_per_unit {
            changes.push(Units);
        }
        changes
    }

    pub(crate) fn fixed_scene(
        instanced: bool,
        area_metal: bool,
        environment_hdr: bool,
        indirect: bool,
        light_groups: bool,
    ) -> Result<Self, String> {
        let mut document: crate::document::Document =
            serde_json::from_str(include_str!("../../docs/fixtures/render-reference.u3d"))
                .map_err(|error| error.to_string())?;
        if instanced {
            let mut copy = document.objects[0].clone();
            copy.id = 2;
            copy.name = "Reference Cube Instance".into();
            copy.position = [1.05, -0.15, -0.25];
            copy.scale = [-0.65, 0.5, 0.8];
            copy.rotation = [12., 30., 8.];
            document.objects.push(copy);
            let configuration = Arc::make_mut(&mut document.render);
            configuration
                .assignments
                .insert(2, configuration.assignments[&1]);
        }
        if area_metal {
            let config = Arc::make_mut(&mut document.render);
            let material = config
                .materials
                .get_mut(&1)
                .ok_or("Missing fixture material")?;
            material.metallic = 1.;
            material.roughness = 0.4;
            let light = config.lights.get_mut(&1).ok_or("Missing fixture light")?;
            light.area = Some(Rectangle {
                width: 1.8,
                height: 1.2,
                normal: [0., 0., -1.],
            });
        }
        if environment_hdr {
            let image = crate::hdr::HdrImage::decode(
                &include_bytes!("../../docs/fixtures/environment-reference.hdr")[..],
                8192,
            )?;
            let config = Arc::make_mut(&mut document.render);
            config.lights.clear();
            config.environment = Some(crate::hdr::Environment {
                path: "environment-reference.hdr".into(),
                intensity: 1.,
                rotation_degrees: 35.,
                group: if light_groups { 2 } else { 0 },
                image: Some(Arc::new(image)),
            });
        }
        if light_groups {
            let config = Arc::make_mut(&mut document.render);
            for (id, position, color, group) in [
                (10, [-1., 1.5, 3.], [1., 0.3, 0.2], 0),
                (11, [1., 1., 2.5], [0.2, 0.45, 1.], 1),
            ] {
                config.lights.insert(
                    id,
                    Light {
                        position,
                        color,
                        group,
                        power_watts: 30.,
                        area: None,
                    },
                );
            }
        }
        if indirect {
            let mut floor = document.objects[0].clone();
            floor.id = 3;
            floor.name = "Reference Bounce Floor".into();
            floor.kind = "plane".into();
            floor.position = [0., -0.03, 0.];
            floor.scale = [2., 1., 2.];
            document.objects.push(floor);
            let config = Arc::make_mut(&mut document.render);
            config.materials.insert(
                2,
                Material {
                    base_color: [0.35, 0.75, 0.45],
                    roughness: 0.7,
                    metallic: 0.,
                },
            );
            config.assignments.insert(3, 2);
            let camera = config.cameras.get_mut(&1).ok_or("Missing fixture camera")?;
            camera.position = [0., 1.2, 4.];
            camera.target = [0., -0.15, 0.];
        }
        document.validate()?;
        let mut editor = Editor::new();
        editor.replace_document(document, None, false);
        let mut scene = Self::capture(&editor);
        scene.indirect = indirect;
        Ok(scene)
    }

    pub(crate) fn ipr_camera(editor: &Editor) -> Option<RenderCamera> {
        editor
            .document
            .render
            .settings
            .camera_id
            .is_none()
            .then(|| RenderCamera {
                position: crate::renderer::camera_basis(editor).0,
                target: editor.camera_target,
                vertical_fov_degrees: 45.,
            })
    }

    pub(crate) fn sample_limit(&self) -> u32 {
        self.info.configuration.settings.samples
    }

    pub(crate) fn gpu_reference_inputs(
        &self,
    ) -> Result<(crate::render_bvh::Acceleration, GpuParams, [u32; 2]), String> {
        self.gpu_inputs(None, None)
    }

    pub(crate) fn gpu_inputs(
        &self,
        camera_fallback: Option<&RenderCamera>,
        viewport_limit: Option<u32>,
    ) -> Result<(crate::render_bvh::Acceleration, GpuParams, [u32; 2]), String> {
        let config = &self.info.configuration;
        let settings = &config.settings;
        let camera = settings
            .camera_id
            .and_then(|id| config.cameras.get(&id))
            .or(camera_fallback)
            .ok_or("Missing render camera")?;
        if config.lights.len() > 16 || self.info.triangles > 250_000 {
            return Err("IPR scene exceeds the triangle or light limit / IPRの形状または光源の上限を超えました / 超出 IPR 三角形或光源上限".into());
        }
        let mut width = settings.width;
        let mut height = settings.height;
        if let Some(limit) = viewport_limit {
            let scale = (limit as f32 / width.max(height) as f32).min(1.);
            width = ((width as f32 * scale).round() as u32).max(1);
            height = ((height as f32 * scale).round() as u32).max(1);
        }
        let forward = normalize(sub(camera.target, camera.position));
        let up = if forward[1].abs() > 0.999 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = normalize(cross(forward, up));
        let up = cross(right, forward);
        let pack = |p: [f32; 3], w| [p[0], p[1], p[2], w];
        let acceleration =
            crate::render_bvh::Acceleration::build(self.instances.iter().map(|instance| {
                let material = instance.material.and_then(|id| config.materials.get(&id));
                let color = material.map_or([0.8; 3], |m| m.base_color);
                let metallic = material.map_or(0., |m| m.metallic);
                let roughness = material.map_or(0.5, |m| m.roughness);
                (
                    instance.geometry.faces(),
                    instance.model,
                    pack(color, metallic),
                    roughness,
                )
            }))?;
        let scene_end = acceleration.scene_end;
        let mut params = [[0.; 4]; 77];
        params[0] = pack(camera.position, settings.meters_per_unit);
        params[1] = pack(
            forward,
            (camera.vertical_fov_degrees.to_radians() * 0.5).tan(),
        );
        params[2] = pack(right, width as f32);
        params[3] = pack(up, height as f32);
        params[76] = [0., 0., width as f32, height as f32];
        params[4][0] = config.lights.len() as f32;
        params[6][2] = scene_end as f32;
        params[72][3] = if self.indirect { 1. } else { 0. };
        params[75][1] = if settings.adaptive_sampling { 1. } else { 0. };
        for (index, light) in config.lights.values().enumerate() {
            let slot = 7 + index * 4;
            params[slot] = pack(light.position, light.power_watts);
            params[slot + 1] = pack(light.color, if light.area.is_some() { 1. } else { 0. });
            params[slot + 3][3] = light.group as f32;
            if let Some(area) = &light.area {
                let (u, v) = area.axes();
                params[slot + 2] = pack(u, 0.);
                params[slot + 3] = pack(v, light.group as f32);
            }
        }
        if let Some(environment) = &config.environment {
            let image = environment.loaded()?;
            params[4][1] = image.width as f32;
            params[4][2] = image.height as f32;
            params[4][3] = environment.intensity;
            params[71][0] = environment.rotation_degrees / 360.;
            params[71][3] = environment.group as f32;
        }
        if viewport_limit.is_some() && config.lights.is_empty() && config.environment.is_none() {
            params[4][0] = 1.;
            params[7] = pack(camera.position, 400.);
            params[8] = [1., 1., 1., 0.];
        }
        Ok((acceleration, params, [width, height]))
    }

    pub(crate) fn environment_pixels(&self) -> &[[f32; 4]] {
        self.info
            .configuration
            .environment
            .as_ref()
            .and_then(|environment| environment.image.as_ref())
            .map_or(&[[0.; 4]], |image| image.pixels.as_slice())
    }

    /// Deterministic illumination probe for small reference scenes.
    pub fn reference_pixel(&self, pixel: [u32; 2]) -> Result<[f32; 3], String> {
        self.reference_sample(pixel, [0.5; 18])
    }

    pub(crate) fn reference_sample(
        &self,
        pixel: [u32; 2],
        offset: [f32; 18],
    ) -> Result<[f32; 3], String> {
        let config = &self.info.configuration;
        let settings = &config.settings;
        if self.info.triangles > 100_000
            || config.lights.len() > 16
            || pixel[0] >= settings.width
            || pixel[1] >= settings.height
        {
            return Err("Reference probe exceeds its scene or pixel limits".into());
        }
        let camera = settings
            .camera_id
            .and_then(|id| config.cameras.get(&id))
            .ok_or("Select a render camera first")?;
        let forward = normalize(sub(camera.target, camera.position));
        let up = if forward[1].abs() > 0.999 {
            [0., 0., 1.]
        } else {
            [0., 1., 0.]
        };
        let right = normalize(cross(forward, up));
        let up = cross(right, forward);
        let tangent = (camera.vertical_fov_degrees.to_radians() * 0.5).tan();
        let x = (2. * (pixel[0] as f32 + offset[0]) / settings.width as f32 - 1.)
            * tangent
            * settings.width as f32
            / settings.height as f32;
        let y = (1. - 2. * (pixel[1] as f32 + offset[1]) / settings.height as f32) * tangent;
        let direction = normalize(std::array::from_fn(|i| {
            forward[i] + x * right[i] + y * up[i]
        }));
        let environment = config
            .environment
            .as_ref()
            .map(|environment| {
                environment.loaded().map(|image| {
                    (
                        image,
                        environment.intensity,
                        environment.rotation_degrees / 360.,
                    )
                })
            })
            .transpose()?;
        let Some((distance, normal, material)) =
            self.hit(camera.position, direction, f32::INFINITY)
        else {
            return Ok(environment.map_or([0.; 3], |(image, intensity, rotation)| {
                image
                    .sample(direction, rotation)
                    .map(|value| value * intensity)
            }));
        };
        let primary = Surface {
            position: on_ray(camera.position, direction, distance),
            normal,
            view: direction.map(|value| -value),
            material: material.and_then(|id| config.materials.get(&id)),
        };
        let mut radiance = self.direct(
            &primary,
            environment,
            DirectSamples {
                light: [offset[2], offset[3]],
                cosine: [offset[4], offset[5]],
                environment: [offset[6], offset[7], offset[8]],
            },
        );
        if self.indirect {
            let bounce = cosine_direction(primary.normal, [offset[9], offset[10]]);
            let origin = primary.offset_origin();
            if let Some((distance, normal, material)) = self.hit(origin, bounce, f32::INFINITY) {
                let secondary = Surface {
                    position: on_ray(origin, bounce, distance),
                    normal,
                    view: bounce.map(|value| -value),
                    material: material.and_then(|id| config.materials.get(&id)),
                };
                let incoming = self.direct(
                    &secondary,
                    environment,
                    DirectSamples {
                        light: [offset[11], offset[12]],
                        cosine: [offset[13], offset[14]],
                        environment: [offset[15], offset[16], offset[17]],
                    },
                );
                let response = primary.brdf(bounce);
                // With a cosine-weighted bounce, cos(theta) / pdf is pi.
                for i in 0..3 {
                    radiance[i] += std::f32::consts::PI * response[i] * incoming[i];
                }
            }
            // An escaping bounce is already covered by direct environment MIS.
        }
        Ok(radiance)
    }

    fn direct(
        &self,
        surface: &Surface<'_>,
        environment: Option<(&crate::hdr::HdrImage, f32, f32)>,
        samples: DirectSamples,
    ) -> [f32; 3] {
        let config = &self.info.configuration;
        let position = surface.position;
        let normal = surface.normal;
        let origin = surface.offset_origin();
        let mut radiance = [0.; 3];
        for light in config.lights.values() {
            let mut sample = light.position;
            let mut emitter_normal = None;
            if let Some(area) = &light.area {
                let (u, v) = area.axes();
                sample = std::array::from_fn(|i| {
                    sample[i] + (samples.light[0] - 0.5) * u[i] + (samples.light[1] - 0.5) * v[i]
                });
                emitter_normal = Some(normalize(cross(u, v)));
            }
            let delta = sub(sample, position);
            let length = dot(delta, delta).sqrt();
            if length <= 1e-5 {
                continue;
            }
            let toward = delta.map(|v| v / length);
            let cosine = dot(normal, toward).max(0.);
            let angular = emitter_normal.map_or(0.25, |emitter| (-dot(emitter, toward)).max(0.));
            if cosine == 0. || angular == 0. {
                continue;
            }
            if self.hit(origin, toward, length - 1e-5).is_some() {
                continue;
            }
            let meters = length * config.settings.meters_per_unit;
            let weight = light.power_watts * cosine * angular
                / (std::f32::consts::PI * (meters * meters).max(1e-12));
            let response = surface.brdf(toward);
            for i in 0..3 {
                radiance[i] += response[i] * light.color[i] * weight;
            }
        }
        if let Some((image, intensity, rotation)) =
            environment.filter(|(_, intensity, _)| *intensity > 0.)
        {
            let toward = cosine_direction(normal, samples.cosine);
            let (importance, importance_pdf) =
                image.importance_direction(samples.environment, rotation);
            for (sample, environment_pdf) in [
                (toward, image.importance_pdf(toward, rotation)),
                (importance, importance_pdf),
            ] {
                let cosine = dot(normal, sample).max(0.);
                if cosine == 0. || self.hit(origin, sample, f32::INFINITY).is_some() {
                    continue;
                }
                let cosine_pdf = cosine / std::f32::consts::PI;
                // Balance heuristic with one sample from each technique: w / pdf = 1 / sum(pdf).
                let weight = intensity * cosine / (cosine_pdf + environment_pdf);
                let incoming = image.sample(sample, rotation);
                let response = surface.brdf(sample);
                for i in 0..3 {
                    radiance[i] += weight * incoming[i] * response[i];
                }
            }
        }
        radiance
    }

    fn hit(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        mut nearest: f32,
    ) -> Option<(f32, [f32; 3], Option<u32>)> {
        let mut hit = None;
        for instance in &self.instances {
            for face in instance.geometry.faces() {
                let [a, b, c] = face.map(|p| crate::renderer::world_point(instance.model, p));
                let ab = sub(b, a);
                let ac = sub(c, a);
                let p = cross(direction, ac);
                let det = dot(ab, p);
                if det.abs() <= 1e-8 {
                    continue;
                }
                let offset = sub(origin, a);
                let u = dot(offset, p) / det;
                let q = cross(offset, ab);
                let v = dot(direction, q) / det;
                if u < 0. || v < 0. || u + v > 1. {
                    continue;
                }
                let distance = dot(ac, q) / det;
                if distance > 1e-5 && distance < nearest {
                    nearest = distance;
                    let mut normal = normalize(cross(ab, ac));
                    if dot(normal, direction) > 0. {
                        normal = normal.map(|v| -v);
                    }
                    hit = Some((distance, normal, instance.material));
                }
            }
        }
        hit
    }
}

struct DirectSamples {
    light: [f32; 2],
    cosine: [f32; 2],
    environment: [f32; 3],
}

struct Surface<'a> {
    position: [f32; 3],
    normal: [f32; 3],
    view: [f32; 3],
    material: Option<&'a Material>,
}

impl Surface<'_> {
    fn offset_origin(&self) -> [f32; 3] {
        on_ray(self.position, self.normal, 1e-5)
    }

    fn brdf(&self, direction: [f32; 3]) -> [f32; 3] {
        brdf(
            self.material.map_or([0.8; 3], |m| m.base_color),
            self.material.map_or(0., |m| m.metallic),
            self.material.map_or(0.5, |m| m.roughness),
            self.normal,
            self.view,
            direction,
        )
    }
}

fn on_ray(origin: [f32; 3], direction: [f32; 3], distance: f32) -> [f32; 3] {
    std::array::from_fn(|i| origin[i] + distance * direction[i])
}

fn cosine_direction(normal: [f32; 3], offset: [f32; 2]) -> [f32; 3] {
    let helper = if normal[1].abs() < 0.999 {
        [0., 1., 0.]
    } else {
        [1., 0., 0.]
    };
    let tangent = normalize(cross(helper, normal));
    let bitangent = cross(normal, tangent);
    let radius = offset[0].sqrt();
    let (sin, cos) = (std::f32::consts::TAU * offset[1]).sin_cos();
    let z = (1. - offset[0]).sqrt();
    normalize(std::array::from_fn(|i| {
        radius * (cos * tangent[i] + sin * bitangent[i]) + z * normal[i]
    }))
}

fn brdf(
    color: [f32; 3],
    metallic: f32,
    roughness: f32,
    normal: [f32; 3],
    view: [f32; 3],
    light: [f32; 3],
) -> [f32; 3] {
    let pi = std::f32::consts::PI;
    let diffuse = color.map(|c| c * (1. - metallic) / pi);
    let nv = dot(normal, view).max(0.);
    let nl = dot(normal, light).max(0.);
    let sum = std::array::from_fn(|i| view[i] + light[i]);
    if metallic == 0. || nv <= 0. || nl <= 0. || dot(sum, sum) <= 1e-12 {
        return diffuse;
    }
    let half = normalize(sum);
    let nh = dot(normal, half).clamp(0., 1.);
    let vh = dot(view, half).clamp(0., 1.);
    let alpha2 = roughness.max(0.04).powi(4);
    let denominator = (1. - nh * nh) + nh * nh * alpha2;
    let distribution = alpha2 / (pi * denominator * denominator);
    let smith = |n: f32| n + (alpha2 + (1. - alpha2) * n * n).sqrt();
    let scale = metallic * distribution / (smith(nv) * smith(nl));
    std::array::from_fn(|i| diffuse[i] + scale * (color[i] + (1. - color[i]) * (1. - vh).powi(5)))
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let length = dot(vector, vector).sqrt();
    vector.map(|v| v / length)
}
