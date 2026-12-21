//! Versioned render inputs. Positions are in scene units and RGB is scene-linear sRGB.
use crate::document::Editor;
mod material_graph;
pub(crate) use material_graph::MaterialGraph;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub base_color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    #[serde(default)]
    pub sss_strength: f32,
    #[serde(default = "sss_color")]
    pub sss_color: [f32; 3],
    #[serde(default = "sss_radius")]
    pub sss_radius: f32,
    #[serde(default)]
    pub clear_coat: f32,
    #[serde(default = "coat_roughness")]
    pub coat_roughness: f32,
    #[serde(default)]
    pub layer_weight: f32,
    #[serde(default = "layer_color")]
    pub layer_color: [f32; 3],
    #[serde(default = "layer_roughness")]
    pub layer_roughness: f32,
    #[serde(default)]
    pub transmission: f32,
    #[serde(default)]
    pub frost: f32,
    #[serde(default = "glass_ior")]
    pub ior: f32,
}

impl Material {
    pub(crate) fn has_sss_settings(&self) -> bool {
        self.sss_strength != 0. || self.sss_radius != sss_radius() || self.sss_color != sss_color()
    }
}

fn sss_color() -> [f32; 3] {
    [1.; 3]
}

fn sss_radius() -> f32 {
    0.2
}

fn coat_roughness() -> f32 {
    0.2
}
fn layer_color() -> [f32; 3] {
    [0.8, 0.45, 0.18]
}
fn layer_roughness() -> f32 {
    0.4
}

fn glass_ior() -> f32 {
    1.5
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
    #[serde(default)]
    pub caustics: bool,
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
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub material_graphs: BTreeMap<u32, MaterialGraph>,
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
            material_graphs: BTreeMap::new(),
            lights: BTreeMap::new(),
            cameras: BTreeMap::new(),
            assignments: BTreeMap::new(),
            environment: None,
            settings: RenderSettings {
                width: 1280,
                height: 720,
                samples: 32,
                adaptive_sampling: adaptive_default(),
                caustics: false,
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
                    && unit(m.sss_strength)
                    && m.sss_color.into_iter().all(unit)
                    && (0.0001..=10_000.).contains(&m.sss_radius)
                    && unit(m.clear_coat)
                    && unit(m.coat_roughness)
                    && unit(m.layer_weight)
                    && unit(m.layer_roughness)
                    && m.layer_color.into_iter().all(unit)
                    && unit(m.transmission)
                    && unit(m.frost)
                    && (1.0..=3.0).contains(&m.ior)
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
        if !valid {
            return Err("Invalid render configuration / 描画設定が不正です / 渲染设置无效".into());
        }
        let mut node_count = 0;
        for (&target, graph) in &self.material_graphs {
            node_count += graph.nodes.len();
            if node_count > 1024 || !self.materials.contains_key(&target) {
                return Err(
                    "Invalid material graph / マテリアルグラフが不正です / 材质节点图无效".into(),
                );
            }
            graph.validate(&self.materials)?;
        }
        Ok(())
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

mod offline;

pub struct RenderScene {
    has_glass: bool,
    offline: Option<crate::render_bvh::CpuTree>,
    info: RenderSceneInfo,
    instances: Vec<Instance>,
    composed: BTreeMap<u32, Material>,
    indirect: bool,
}

impl RenderScene {
    pub fn capture(editor: &Editor) -> Result<Self, String> {
        let configuration = editor.document.render.clone();
        let mut instances = Vec::new();
        let mut triangles = 0;
        for object in editor
            .document
            .objects
            .iter()
            .filter(|object| editor.document.object_visible(object))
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
        let mut composed = BTreeMap::new();
        for id in instances.iter().filter_map(|instance| instance.material) {
            if let (Some(graph), std::collections::btree_map::Entry::Vacant(entry)) =
                (configuration.material_graphs.get(&id), composed.entry(id))
            {
                entry.insert(graph.evaluate(&configuration.materials)?);
            }
        }
        Ok(Self {
            has_glass: instances.iter().any(|instance| {
                instance
                    .material
                    .and_then(|id| {
                        composed
                            .get(&id)
                            .or_else(|| configuration.materials.get(&id))
                    })
                    .is_some_and(|m| m.transmission > 0.)
            }),
            offline: None,
            info: RenderSceneInfo {
                revision: editor.revision,
                document_epoch: editor.document_epoch,
                content_revision: editor.content_revision,
                instance_count: instances.len(),
                triangles,
                configuration,
            },
            instances,
            composed,
            indirect: true,
        })
    }

    fn material(&self, material: Option<u32>) -> Option<&Material> {
        material.and_then(|id| {
            self.composed
                .get(&id)
                .or_else(|| self.info.configuration.materials.get(&id))
        })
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
        if a.materials != b.materials
            || a.assignments != b.assignments
            || a.material_graphs.len() != b.material_graphs.len()
            || a.material_graphs.iter().any(|(id, before)| {
                b.material_graphs
                    .get(id)
                    .is_none_or(|after| !before.same_evaluation(after))
            })
        {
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
            || a.settings.caustics != b.settings.caustics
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
        glass: bool,
        frost: Option<f32>,
        caustics: Option<bool>,
        environment_only: bool,
        clear_coat: bool,
        layered: bool,
        sss: Option<bool>,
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
        if glass {
            document.objects[0].rotation = [12., 26., 0.];
            let m = Arc::make_mut(&mut document.render)
                .materials
                .get_mut(&1)
                .ok_or("Missing glass material")?;
            m.base_color = [0.85, 0.96, 1.];
            m.transmission = 1.;
            m.frost = frost.unwrap_or_default();
            m.ior = glass_ior();
        }
        if environment_hdr {
            let image = crate::hdr::HdrImage::decode(
                &include_bytes!("../../docs/fixtures/environment-reference.hdr")[..],
                8192,
            )?;
            let config = Arc::make_mut(&mut document.render);
            if frost.is_none() {
                config.lights.clear();
            }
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
        if indirect || frost.is_some() {
            let mut floor = document.objects[0].clone();
            floor.id = 3;
            floor.name = "Reference Bounce Floor".into();
            floor.kind = "plane".into();
            floor.position = [0., -0.03, 0.];
            if frost.is_some() {
                floor.rotation = [0.; 3];
                floor.position[1] = -0.8;
                if let Some(light) = Arc::make_mut(&mut document.render).lights.get_mut(&1) {
                    light.position = [1., 3., 1.];
                }
            }
            floor.scale = [2., 1., 2.];
            document.objects.push(floor);
            let config = Arc::make_mut(&mut document.render);
            config.materials.insert(
                2,
                Material {
                    base_color: [0.35, 0.75, 0.45],
                    roughness: 0.7,
                    metallic: 0.,
                    sss_strength: 0.,
                    sss_color: sss_color(),
                    sss_radius: sss_radius(),
                    clear_coat: 0.,
                    coat_roughness: coat_roughness(),
                    layer_weight: 0.,
                    layer_color: layer_color(),
                    layer_roughness: layer_roughness(),
                    transmission: 0.,
                    frost: 0.,
                    ior: glass_ior(),
                },
            );
            config.assignments.insert(3, 2);
            let camera = config.cameras.get_mut(&1).ok_or("Missing fixture camera")?;
            camera.position = [0., 1.2, 4.];
            camera.target = [0., -0.15, 0.];
        }
        if let Some(enabled) = caustics {
            document.objects[0].kind = "sphere".into();
            document.objects[0].rotation = [0.; 3];
            let floor = document
                .objects
                .iter_mut()
                .find(|o| o.id == 3)
                .ok_or("Missing receiver")?;
            floor.position[1] = -0.3;
            let config = Arc::make_mut(&mut document.render);
            config.settings.caustics = enabled;
            let light = config.lights.get_mut(&1).ok_or("Missing emitter")?;
            light.position = [-1.5, 3., -1.];
            if let Some(area) = &mut light.area {
                area.normal = normalize([1.5, -3., 1.]);
                area.width = 0.25;
                area.height = 0.25;
            }
            config
                .cameras
                .get_mut(&1)
                .ok_or("Missing fixture camera")?
                .position = [0., 2.2, 3.];
        }
        if clear_coat || layered {
            let config = Arc::make_mut(&mut document.render);
            let m = config
                .materials
                .get_mut(&1)
                .ok_or("Missing fixture material")?;
            if clear_coat {
                m.clear_coat = 1.;
                m.coat_roughness = 0.32;
            }
            if layered {
                m.layer_weight = 0.65;
                m.layer_color = [0.12, 0.4, 0.76];
                m.layer_roughness = 0.48;
            }
        }
        if let Some(enabled) = sss {
            document.objects[0].kind = "sphere".into();
            let config = Arc::make_mut(&mut document.render);
            let material = config
                .materials
                .get_mut(&1)
                .ok_or("Missing SSS fixture material")?;
            material.base_color = [0.85, 0.68, 0.48];
            material.metallic = 0.;
            material.transmission = 0.;
            material.sss_strength = if enabled { 0.85 } else { 0. };
            material.sss_color = [1., 0.72, 0.48];
            material.sss_radius = 0.35;
            if let Some(light) = config.lights.get_mut(&1) {
                light.position = [1.5, 0.8, 0.2];
                if let Some(area) = &mut light.area {
                    area.normal = normalize([-1.5, -0.8, -0.2]);
                }
            }
        }
        if environment_only {
            Arc::make_mut(&mut document.render).lights.clear();
        }
        document.validate()?;
        let mut editor = Editor::new();
        editor.replace_document(document, None, false);
        let mut scene = Self::capture(&editor)?;
        if caustics.is_some() || sss.is_some() {
            scene.prepare_cpu_tree(&std::sync::atomic::AtomicBool::new(false))?;
        }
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
                let material = self.material(instance.material);
                let color = material.map_or([0.8; 3], |m| m.base_color);
                let metallic = material.map_or(0., |m| m.metallic);
                let roughness = material.map_or(0.5, |m| m.roughness);
                (
                    instance.geometry.faces(),
                    instance.model,
                    pack(color, metallic),
                    roughness,
                    material.map_or([0., 1., 0., 0.], |m| {
                        [m.transmission, m.ior, m.frost, m.clear_coat]
                    }),
                    material.map_or([0.; 4], |m| pack(m.layer_color, m.layer_weight)),
                    material.map_or([0.; 3], |m| {
                        [m.coat_roughness, m.layer_roughness, m.sss_radius]
                    }),
                    material.map_or([0.; 4], |m| pack(m.sss_color, m.sss_strength)),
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
        if settings.caustics && self.has_glass {
            // Independent of the number of local emitters, including HDR-only scenes.
            params[5][2] = 1.;
            for index in 0..config.lights.len() {
                params[9 + index * 4][3] = 1.;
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
        if (self.offline.is_none() && (self.info.triangles > 100_000 || config.lights.len() > 16))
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
        let mut seed = offset[0].to_bits()
            ^ pixel[0].wrapping_mul(0x9e3779b9)
            ^ pixel[1].wrapping_mul(0x85ebca6b);
        let mut weight = [1.; 3];
        let mut ray = direction;
        let Some(primary) = self.glass_path(
            camera.position,
            &mut ray,
            &mut weight,
            &mut seed,
            &mut false,
        ) else {
            return Ok(environment.map_or([0.; 3], |(image, intensity, rotation)| {
                let rgb = image.sample(ray, rotation);
                std::array::from_fn(|i| rgb[i] * intensity * weight[i])
            }));
        };
        let mut radiance = self.direct(
            primary,
            environment,
            DirectSamples {
                light: [offset[2], offset[3]],
                cosine: [offset[4], offset[5]],
                environment: [offset[6], offset[7], offset[8]],
            },
            seed,
        );
        if self.indirect {
            let bounce = cosine_direction(primary.normal, [offset[9], offset[10]]);
            let origin = primary.offset_origin();

            let mut secondary_ray = bounce;
            let mut secondary_weight = [1.; 3];
            if let Some(secondary) = self.glass_path(
                origin,
                &mut secondary_ray,
                &mut secondary_weight,
                &mut seed,
                &mut false,
            ) {
                let incoming = self.direct(
                    secondary,
                    environment,
                    DirectSamples {
                        light: [offset[11], offset[12]],
                        cosine: [offset[13], offset[14]],
                        environment: [offset[15], offset[16], offset[17]],
                    },
                    seed ^ 0x85ebca6b,
                );
                let response = primary.brdf(bounce);
                // With a cosine-weighted bounce, cos(theta) / pdf is pi.
                for i in 0..3 {
                    radiance[i] +=
                        std::f32::consts::PI * response[i] * incoming[i] * secondary_weight[i];
                }
            }
        }
        Ok(std::array::from_fn(|i| radiance[i] * weight[i]))
    }

    // Sample one branch at each dielectric interface. Closed solids in air.
    fn glass_path(
        &self,
        mut origin: [f32; 3],
        ray: &mut [f32; 3],
        weight: &mut [f32; 3],
        seed: &mut u32,
        transmitted: &mut bool,
    ) -> Option<Surface<'_>> {
        let mut inside = false;
        for _ in 0..12 {
            let Hit {
                distance,
                normal,
                instance,
            } = self.hit(origin, *ray, f32::INFINITY)?;
            let position = on_ray(origin, *ray, distance);
            let material = self.material(self.instances[instance].material);
            let surface = Surface {
                position,
                normal,
                view: ray.map(|v| -v),
                material,
                instance,
            };
            let Some(m) = material else {
                return Some(surface);
            };
            if m.transmission == 0. || (!inside && glass_random(seed) >= m.transmission) {
                return Some(surface);
            }
            let eta = if inside { m.ior } else { 1. / m.ior };
            let cos = (-dot(normal, *ray)).clamp(0., 1.);
            let k = 1. - eta * eta * (1. - cos * cos);
            let r0 = ((m.ior - 1.) / (m.ior + 1.)).powi(2);
            let grazing = if inside { k.max(0.).sqrt() } else { cos };
            let reflectance = if m.ior == 1. {
                0.
            } else {
                r0 + (1. - r0) * (1. - grazing).powi(5)
            };
            if k < 0. || glass_random(seed) < reflectance {
                *ray = normalize(std::array::from_fn(|i| ray[i] + 2. * cos * normal[i]));
                origin = on_ray(position, normal, 1e-4);
            } else {
                *ray = normalize(std::array::from_fn(|i| {
                    eta * ray[i] + (eta * cos - k.sqrt()) * normal[i]
                }));
                if m.frost > 0. {
                    let scatter = cosine_direction(
                        normal.map(|v| -v),
                        [glass_random(seed), glass_random(seed)],
                    );
                    *ray = normalize(std::array::from_fn(|i| {
                        ray[i] * (1. - m.frost) + scatter[i] * m.frost
                    }));
                }
                if !inside {
                    for (w, tint) in weight.iter_mut().zip(m.base_color) {
                        *w *= tint;
                    }
                }
                *transmitted = true;
                inside = !inside;
                origin = on_ray(position, normal, -1e-4);
            }
        }
        *weight = [0.; 3];
        None
    }

    // Straight-line light visibility. Apply tint once per solid and Fresnel loss at both boundaries.
    fn shadow_transmission(
        &self,
        mut origin: [f32; 3],
        direction: [f32; 3],
        mut limit: f32,
    ) -> [f32; 3] {
        let mut throughput = [1.; 3];
        let mut inside = false;
        for _ in 0..12 {
            let Some(Hit {
                distance,
                normal,
                instance,
            }) = self.hit(origin, direction, limit)
            else {
                return throughput;
            };
            let Some(m) = self.material(self.instances[instance].material) else {
                return [0.; 3];
            };
            if m.transmission == 0. {
                return [0.; 3];
            }
            let cosine = (-dot(normal, direction)).clamp(0., 1.);
            let r0 = ((m.ior - 1.) / (m.ior + 1.)).powi(2);
            let pass = if m.ior == 1. {
                1.
            } else {
                (1. - r0) * (1. - (1. - cosine).powi(5))
            };
            for (value, tint) in throughput.iter_mut().zip(m.base_color) {
                *value *= pass;
                if !inside {
                    *value *= tint * m.transmission * (1. - 0.5 * m.frost);
                }
            }
            inside = !inside;
            let advance = distance + 1e-4;
            if advance >= limit {
                return throughput;
            }
            origin = on_ray(origin, direction, advance);
            limit -= advance;
        }
        [0.; 3]
    }

    // Estimate incident flux with a normalized disk kernel. Sample the cosine
    // distribution restricted to sin²(theta) <= 0.16 around the receiver.
    fn caustic(
        &self,
        surface: &Surface<'_>,
        light: [f32; 3],
        emitter: Option<[f32; 3]>,
        toward: [f32; 3],
        distance: f32,
        random: [f32; 2],
        response: SurfaceResponse,
    ) -> [f32; 3] {
        let mut result = [0.; 3];
        let radius2 = 0.0025 * distance * distance;
        let axis = toward.map(|x| -x);
        let mut seed = random[0].to_bits() ^ random[1].to_bits().rotate_left(16);
        for i in 0..4 {
            let initial = cosine_direction(
                axis,
                [
                    (i as f32 + random[0]) * 0.04,
                    (random[1] + i as f32 * 0.618034).fract(),
                ],
            );
            let angular = emitter.map_or(0.25, |n| dot(n, initial).max(0.));
            let mut ray = initial;
            let mut throughput = [1.; 3];
            let mut transmitted = false;
            let Some(receiver) = self.glass_path(
                light,
                &mut ray,
                &mut throughput,
                &mut seed,
                &mut transmitted,
            ) else {
                continue;
            };
            if !transmitted || dot(surface.normal, receiver.normal) < 0.95 {
                continue;
            }
            let delta = sub(receiver.position, surface.position);
            let falloff = 1. - dot(delta, delta) / radius2;
            if falloff <= 0. || dot(delta, surface.normal).abs() > distance * 0.005 {
                continue;
            }
            let response = surface.brdf_with(receiver.view, response);
            let scale = 0.08 * angular * falloff / (radius2 * dot(axis, initial));
            for c in 0..3 {
                result[c] += response[c] * throughput[c] * scale;
            }
        }
        result
    }

    fn direct(
        &self,
        surface: Surface<'_>,
        environment: Option<(&crate::hdr::HdrImage, f32, f32)>,
        samples: DirectSamples,
        mut seed: u32,
    ) -> [f32; 3] {
        let mut response = surface.response();
        let Some(m) = surface
            .material
            .filter(|m| m.sss_strength > 0. && m.metallic < 1.)
        else {
            return self.direct_at(&surface, environment, samples, response);
        };

        // Importance sample a disk with density proportional to 1 - r²/R².
        let disk = 1. - (1. - glass_random(&mut seed)).sqrt();
        let angle = glass_random(&mut seed);
        let probe = cosine_direction(surface.normal, [disk, angle]);
        let tangent = on_ray(probe, surface.normal, -dot(probe, surface.normal));
        let radius = m.sss_radius;
        let origin = on_ray(
            on_ray(surface.position, tangent, radius),
            surface.normal,
            radius,
        );
        let axis = surface.normal.map(|component| -component);
        let mut entry = surface;
        if let Some(hit) = self.hit(origin, axis, 2. * radius) {
            if hit.instance == surface.instance && dot(hit.normal, surface.normal) >= 0.5 {
                entry.position = on_ray(origin, axis, hit.distance);
                entry.normal = hit.normal;
            }
        }

        response.diffuse_scale = [1. - m.sss_strength; 3];
        let local = self.direct_at(&surface, environment, samples, response);
        response.diffuse_scale = m.sss_color.map(|c| c * m.sss_strength);
        response.reflection = false;
        let scattered = self.direct_at(&entry, environment, samples, response);
        std::array::from_fn(|i| local[i] + scattered[i])
    }

    fn direct_at(
        &self,
        surface: &Surface<'_>,
        environment: Option<(&crate::hdr::HdrImage, f32, f32)>,
        samples: DirectSamples,
        response: SurfaceResponse,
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
            let visibility = if config.settings.caustics && self.has_glass {
                let focused = self.caustic(
                    surface,
                    sample,
                    emitter_normal,
                    toward,
                    length,
                    samples.cosine,
                    response,
                );
                let power = light.power_watts
                    / (std::f32::consts::PI * config.settings.meters_per_unit.powi(2));
                for i in 0..3 {
                    radiance[i] += focused[i] * light.color[i] * power;
                }
                if self.hit(origin, toward, length - 1e-5).is_some() {
                    continue;
                }
                [1.; 3]
            } else {
                self.shadow_transmission(origin, toward, length - 1e-5)
            };
            let meters = length * config.settings.meters_per_unit;
            let weight = light.power_watts * cosine * angular
                / (std::f32::consts::PI * (meters * meters).max(1e-12));
            let response = surface.brdf_with(toward, response);
            for i in 0..3 {
                radiance[i] += response[i] * light.color[i] * weight * visibility[i];
            }
        }
        if let Some((image, intensity, rotation)) =
            environment.filter(|(_, intensity, _)| *intensity > 0.)
        {
            let toward = cosine_direction(normal, samples.cosine);
            let (importance, importance_pdf) =
                image.importance_direction(samples.environment, rotation);
            // Sample in receiver space. Only the radiance lookup moves to the
            // exit direction, so both MIS densities stay in the original measure.
            let seed = samples.light[0].to_bits() ^ samples.light[1].to_bits().rotate_left(16);
            for (sample, environment_pdf, mut path_seed) in [
                (toward, image.importance_pdf(toward, rotation), seed),
                (importance, importance_pdf, seed ^ 0x85ebca6b),
            ] {
                let cosine = dot(normal, sample).max(0.);
                if cosine == 0. {
                    continue;
                }
                let mut exit = sample;
                let mut visibility = [1.; 3];
                if config.settings.caustics && self.has_glass {
                    if self
                        .glass_path(
                            origin,
                            &mut exit,
                            &mut visibility,
                            &mut path_seed,
                            &mut false,
                        )
                        .is_some()
                    {
                        continue;
                    }
                } else {
                    visibility = self.shadow_transmission(origin, sample, f32::INFINITY);
                }
                let cosine_pdf = cosine / std::f32::consts::PI;
                // Balance heuristic with one sample from each technique: w / pdf = 1 / sum(pdf).
                let weight = intensity * cosine / (cosine_pdf + environment_pdf);
                let incoming = image.sample(exit, rotation);
                let response = surface.brdf_with(sample, response);
                for i in 0..3 {
                    radiance[i] += weight * incoming[i] * response[i] * visibility[i];
                }
            }
        }
        radiance
    }

    fn hit(&self, origin: [f32; 3], direction: [f32; 3], limit: f32) -> Option<Hit> {
        let mut nearest = limit;
        let mut hit = None;
        let mut intersect = |[a, b, c]: crate::mesh::Face, instance| {
            let ab = sub(b, a);
            let ac = sub(c, a);
            let p = cross(direction, ac);
            let det = dot(ab, p);
            if det.abs() <= 1e-8 {
                return nearest;
            }
            let offset = sub(origin, a);
            let u = dot(offset, p) / det;
            let q = cross(offset, ab);
            let v = dot(direction, q) / det;
            if u < 0. || v < 0. || u + v > 1. {
                return nearest;
            }
            let distance = dot(ac, q) / det;
            if distance > 1e-5 && distance < nearest {
                nearest = distance;
                let mut normal = normalize(cross(ab, ac));
                if dot(normal, direction) > 0. {
                    normal = normal.map(|v| -v);
                }
                hit = Some(Hit {
                    distance,
                    normal,
                    instance,
                });
            }
            nearest
        };
        if let Some(tree) = &self.offline {
            tree.trace(origin, direction, limit, intersect);
        } else {
            for (index, instance) in self.instances.iter().enumerate() {
                for face in instance.geometry.faces() {
                    intersect(
                        face.map(|p| crate::renderer::world_point(instance.model, p)),
                        index,
                    );
                }
            }
        }
        hit
    }
}

struct Hit {
    distance: f32,
    normal: [f32; 3],
    instance: usize,
}

#[derive(Clone, Copy)]
struct DirectSamples {
    light: [f32; 2],
    cosine: [f32; 2],
    environment: [f32; 3],
}

#[derive(Clone, Copy)]
struct Surface<'a> {
    position: [f32; 3],
    normal: [f32; 3],
    view: [f32; 3],
    material: Option<&'a Material>,
    instance: usize,
}

#[derive(Clone, Copy)]
struct SurfaceResponse {
    diffuse_scale: [f32; 3],
    reflection: bool,
    exit_cosine: f32,
}

impl Surface<'_> {
    fn offset_origin(&self) -> [f32; 3] {
        on_ray(self.position, self.normal, 1e-5)
    }

    fn brdf(&self, direction: [f32; 3]) -> [f32; 3] {
        self.brdf_with(direction, self.response())
    }

    fn response(&self) -> SurfaceResponse {
        SurfaceResponse {
            diffuse_scale: [1.; 3],
            reflection: true,
            exit_cosine: dot(self.normal, self.view).clamp(0., 1.),
        }
    }

    fn brdf_with(&self, direction: [f32; 3], response: SurfaceResponse) -> [f32; 3] {
        let color = self.material.map_or([0.8; 3], |m| m.base_color);
        let mut result = brdf(
            color,
            self.material.map_or(0., |m| m.metallic),
            self.material.map_or(0.5, |m| m.roughness),
            self.normal,
            self.view,
            direction,
            response,
        );
        let Some(m) = self.material else {
            return result;
        };
        // Stack colored specular film and then a neutral dielectric over the base.
        for (weight, color, roughness) in [
            (m.layer_weight, m.layer_color, m.layer_roughness),
            (m.clear_coat, [0.04; 3], m.coat_roughness),
        ] {
            if weight <= 0. {
                continue;
            }
            let reflection = brdf(
                color,
                1.,
                roughness,
                self.normal,
                self.view,
                direction,
                response,
            );
            let pass = |cosine: f32| 1. - (1. - cosine).powi(5);
            let transmission =
                pass(response.exit_cosine) * pass(dot(self.normal, direction).clamp(0., 1.));
            for i in 0..3 {
                let through = (1. - color[i]).powi(2) * transmission;
                result[i] = result[i] * (1. - weight + weight * through) + weight * reflection[i];
            }
        }
        result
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
    response: SurfaceResponse,
) -> [f32; 3] {
    let pi = std::f32::consts::PI;
    let diffuse =
        std::array::from_fn(|i| color[i] * (1. - metallic) / pi * response.diffuse_scale[i]);
    if !response.reflection || metallic == 0. {
        return diffuse;
    }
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

fn glass_random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_add(0x9e3779b9);
    let mut x = *seed;
    x = (x ^ (x >> 16)).wrapping_mul(0x7feb352d);
    x = (x ^ (x >> 15)).wrapping_mul(0x846ca68b);
    ((x ^ (x >> 16)) >> 8) as f32 / 16777216.
}
