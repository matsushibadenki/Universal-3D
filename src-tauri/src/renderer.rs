use crate::document::{Editor, Object, RenderChange};
use crate::viewport::{ViewKind, ViewLayout};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use wgpu::util::DeviceExt;

type Matrix = [[f32; 4]; 4];
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 3],
    edge_a: [f32; 3],
    edge_b: [f32; 3],
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Instance {
    model: Matrix,
    color: [f32; 4],
}
struct Batch {
    vertices: wgpu::Buffer,
    vertex_count: u32,
    instances: VertexBuffer,
    instance_count: u32,
}
struct GpuScene {
    triangles: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    gizmo_pipeline: wgpu::RenderPipeline,
    views: [GpuView; 4],
    grids: [wgpu::Buffer; 3],
    batches: [Batch; 3],
    instance_cache: IncrementalInstances,
    meshes: HashMap<u64, (std::sync::Arc<crate::mesh::Mesh>, Batch)>,
    mesh_revision: Option<u64>,
    subdivided_vertices: [Option<wgpu::Buffer>; 3],
    derived_vertices: HashMap<usize, (std::sync::Weak<crate::mesh::Mesh>, wgpu::Buffer)>,
}
struct GpuView {
    camera: wgpu::Buffer,
    camera_bind: wgpu::BindGroup,
    previous_camera: Option<Matrix>,
    gizmo_vertices: wgpu::Buffer,
    gizmo_count: u32,
}
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth: wgpu::TextureView,
    scene: GpuScene,
    views: ViewLayout,
    pub ui_scale: f32,
    ipr: Option<crate::ipr::Ipr>,
    ipr_error: Option<String>,
    render_history: Option<crate::render_history::History>,
    history_capture_pending: Arc<std::sync::atomic::AtomicBool>,
    ipr_in_flight: Arc<std::sync::atomic::AtomicBool>,
}
struct VertexBuffer {
    buffer: wgpu::Buffer,
    capacity: u64,
    previous: Vec<Instance>,
}
impl VertexBuffer {
    fn new(device: &wgpu::Device, capacity: u64) -> Self {
        let mut usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;
        if cfg!(test) {
            usage |= wgpu::BufferUsages::COPY_SRC;
        }
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Reusable instances"),
                size: capacity,
                usage,
                mapped_at_creation: false,
            }),
            capacity,
            previous: Vec::new(),
        }
    }
    // Returns bytes submitted, also used by GPU regression tests.
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, values: &[Instance]) -> u64 {
        let required = std::mem::size_of_val(values) as u64;
        if required > self.capacity {
            // A fresh allocation has no retained contents: upload the entire active prefix.
            *self = Self::new(device, allocation_size(required));
        }
        let ranges = changed_ranges(&self.previous, values);
        let mut uploaded = 0;
        for range in ranges {
            let bytes = bytemuck::cast_slice(&values[range.clone()]);
            let offset = (range.start * std::mem::size_of::<Instance>()) as u64;
            queue.write_buffer(&self.buffer, offset, bytes);
            uploaded += bytes.len() as u64;
        }
        self.previous.clear();
        self.previous.extend_from_slice(values);
        uploaded
    }
}
// Consecutive dirty slots share one write. Compaction after deletion is handled
// by comparing the new active prefix; stale tail slots are excluded by draw count.
fn changed_ranges(previous: &[Instance], next: &[Instance]) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = None;
    for (index, value) in next.iter().enumerate() {
        if previous.get(index) != Some(value) {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            ranges.push(begin..index);
        }
    }
    if let Some(begin) = start {
        ranges.push(begin..next.len());
    }
    ranges
}
fn allocation_size(required: u64) -> u64 {
    required.max(256).next_power_of_two()
}
fn depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Viewport depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}
impl GpuScene {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Instanced scene"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x3],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4],
        };
        let make = |topology, entry, buffers: &[wgpu::VertexBufferLayout<'_>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: entry != "vs_gizmo",
                    depth_compare: if entry == "vs_gizmo" {
                        wgpu::CompareFunction::Always
                    } else {
                        wgpu::CompareFunction::LessEqual
                    },
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let lines = make(
            wgpu::PrimitiveTopology::LineList,
            "vs_grid",
            std::slice::from_ref(&vertex_layout),
        );
        let gizmo_pipeline = make(
            wgpu::PrimitiveTopology::TriangleList,
            "vs_gizmo",
            std::slice::from_ref(&vertex_layout),
        );
        let triangles = make(
            wgpu::PrimitiveTopology::TriangleList,
            "vs_mesh",
            &[vertex_layout, instance_layout],
        );
        let static_buffer = |vertices: &[Vertex]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Shared geometry"),
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        let mut grid = Vec::new();
        for i in -20..=20 {
            let color = if i == 0 {
                [0.32, 0.4, 0.32]
            } else {
                [0.025, 0.032, 0.04]
            };
            for position in [
                [i as f32, -0.51, -20.],
                [i as f32, -0.51, 20.],
                [-20., -0.51, i as f32],
                [20., -0.51, i as f32],
            ] {
                grid.push(Vertex {
                    position,
                    edge_a: color,
                    edge_b: [0.; 3],
                });
            }
        }
        let batches = ["cube", "sphere", "plane"].map(|kind| {
            let vertices: Vec<Vertex> = geometry(kind)
                .iter()
                .flat_map(|face| {
                    face.map(|position| Vertex {
                        position,
                        edge_a: sub(face[1], face[0]),
                        edge_b: sub(face[2], face[0]),
                    })
                })
                .collect();
            Batch {
                vertices: static_buffer(&vertices),
                vertex_count: vertices.len() as u32,
                instances: VertexBuffer::new(device, 256),
                instance_count: 0,
            }
        });
        let views = std::array::from_fn(|_| {
            let camera = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Camera matrix"),
                size: 64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let camera_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &bind_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                }],
            });
            let gizmo_vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Transform handles"),
                size: (2048 * std::mem::size_of::<Vertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            GpuView {
                camera,
                camera_bind,
                previous_camera: None,
                gizmo_vertices,
                gizmo_count: 0,
            }
        });
        let grids = [
            static_buffer(&grid),
            static_buffer(
                &grid
                    .iter()
                    .map(|vertex| Vertex {
                        position: [vertex.position[0], vertex.position[2], vertex.position[1]],
                        ..*vertex
                    })
                    .collect::<Vec<_>>(),
            ),
            static_buffer(
                &grid
                    .iter()
                    .map(|vertex| Vertex {
                        position: [vertex.position[1], vertex.position[2], vertex.position[0]],
                        ..*vertex
                    })
                    .collect::<Vec<_>>(),
            ),
        ];
        Self {
            triangles,
            lines,
            gizmo_pipeline,
            views,
            grids,
            batches,
            instance_cache: IncrementalInstances::default(),
            meshes: HashMap::new(),
            mesh_revision: None,
            subdivided_vertices: Default::default(),
            derived_vertices: HashMap::new(),
        }
    }
    #[cfg(test)]
    fn update(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, editor: &Editor, aspect: f32) {
        self.views[0].upload_camera(queue, camera_matrix(editor, aspect));
        self.update_geometry(device, queue, editor);
    }

    fn update_geometry(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, editor: &Editor) {
        self.update_meshes(device, queue, editor);
        let update = self.instance_cache.update(editor);
        for (index, batch) in self.batches.iter_mut().enumerate() {
            let instances = &self.instance_cache.groups[index];
            batch.instance_count = instances.len() as u32;
            if update.full
                || std::mem::size_of_val(instances.as_slice()) as u64 > batch.instances.capacity
            {
                batch.instances.upload(device, queue, instances);
            } else {
                batch
                    .instances
                    .previous
                    .resize(instances.len(), bytemuck::Zeroable::zeroed());
                for range in &update.ranges[index] {
                    let bytes = bytemuck::cast_slice(&instances[range.clone()]);
                    queue.write_buffer(
                        &batch.instances.buffer,
                        (range.start * std::mem::size_of::<Instance>()) as u64,
                        bytes,
                    );
                    batch.instances.previous[range.clone()]
                        .copy_from_slice(&instances[range.clone()]);
                }
            }
        }
    }
    fn update_meshes(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, editor: &Editor) {
        if self.mesh_revision == Some(editor.render_revision) {
            return;
        }
        let full = self.mesh_revision.is_none_or(|r| {
            r > editor.render_revision
                || editor
                    .render_changes
                    .front()
                    .is_none_or(|(first, _)| r + 1 < *first)
                || editor
                    .render_changes
                    .iter()
                    .any(|(v, c)| *v > r && matches!(c, RenderChange::Reset))
        });
        let ids: HashSet<u64> = if full {
            self.meshes.clear();
            editor
                .document
                .objects
                .iter()
                .filter(|o| o.uses_mesh_asset())
                .map(|o| o.id)
                .collect()
        } else {
            editor
                .render_changes
                .iter()
                .filter(|(r, _)| *r > self.mesh_revision.unwrap())
                .flat_map(|(_, c)| match c {
                    RenderChange::Objects(ids) => ids.clone(),
                    _ => vec![],
                })
                .collect()
        };
        for id in ids {
            let object = editor.indexed_object(id).map(|(_, o)| o);
            let asset = object
                .filter(|o| editor.document.object_visible(o))
                .and_then(|o| editor.document.evaluated_mesh(o));
            let (Some(object), Some(asset)) = (object, asset) else {
                self.meshes.remove(&id);
                continue;
            };
            if self
                .meshes
                .get(&id)
                .is_none_or(|(previous, _)| !std::sync::Arc::ptr_eq(previous, asset))
            {
                let create_vertices = || {
                    let vertices: Vec<Vertex> = asset
                        .triangles
                        .iter()
                        .flat_map(|face| {
                            face.map(|position| Vertex {
                                position,
                                edge_a: sub(face[1], face[0]),
                                edge_b: sub(face[2], face[0]),
                            })
                        })
                        .collect();
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("Evaluated mesh"),
                        contents: bytemuck::cast_slice(&vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    })
                };
                let vertices = if object.mesh_id.is_none() && object.subdivided() {
                    self.subdivided_vertices[shape_batch(object)]
                        .get_or_insert_with(create_vertices)
                        .clone()
                } else if object.derived_mesh.is_some() {
                    let key = Arc::as_ptr(asset) as usize;
                    self.derived_vertices
                        .entry(key)
                        .or_insert_with(|| (Arc::downgrade(asset), create_vertices()))
                        .1
                        .clone()
                } else {
                    create_vertices()
                };
                let batch = Batch {
                    vertices,
                    vertex_count: (asset.triangles.len() * 3) as u32,
                    instances: VertexBuffer::new(device, 256),
                    instance_count: 0,
                };
                self.meshes.insert(id, (asset.clone(), batch));
            }
            let (_, batch) = self.meshes.get_mut(&id).unwrap();
            let color = if editor.document.selected == Some(id) {
                [0.65, 0.79, 0.45, 1.]
            } else {
                [asset.color[0], asset.color[1], asset.color[2], 1.]
            };
            let instances: Vec<Instance> = (0..=usize::from(object.evaluated_mirror()))
                .map(|mirror| Instance {
                    model: model_matrix(object, mirror != 0),
                    color,
                })
                .collect();
            batch.instances.upload(device, queue, &instances);
            batch.instance_count = instances.len() as u32;
        }
        self.derived_vertices
            .retain(|_, (asset, _)| asset.strong_count() > 0);
        self.mesh_revision = Some(editor.render_revision);
    }
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        panes: &[(ViewKind, [u32; 4])],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Instanced viewport"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.008,
                        g: 0.01,
                        b: 0.013,
                        a: 1.,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for (slot, (kind, [x, y, width, height])) in panes.iter().copied().enumerate() {
            let view = &self.views[slot];
            pass.set_viewport(x as f32, y as f32, width as f32, height as f32, 0., 1.);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_bind_group(0, &view.camera_bind, &[]);
            pass.set_pipeline(&self.lines);
            pass.set_vertex_buffer(
                0,
                self.grids[match kind {
                    ViewKind::Front => 1,
                    ViewKind::Side => 2,
                    _ => 0,
                }]
                .slice(..),
            );
            pass.draw(0..164, 0..1);
            pass.set_pipeline(&self.triangles);
            for batch in self
                .batches
                .iter()
                .chain(self.meshes.values().map(|(_, batch)| batch))
            {
                if batch.instance_count == 0 {
                    continue;
                }
                pass.set_vertex_buffer(0, batch.vertices.slice(..));
                pass.set_vertex_buffer(1, batch.instances.buffer.slice(..));
                pass.draw(0..batch.vertex_count, 0..batch.instance_count);
            }
            if view.gizmo_count > 0 {
                pass.set_pipeline(&self.gizmo_pipeline);
                pass.set_vertex_buffer(0, view.gizmo_vertices.slice(..));
                pass.draw(0..view.gizmo_count, 0..1);
            }
        }
    }
}
impl GpuView {
    fn upload_camera(&mut self, queue: &wgpu::Queue, matrix: Matrix) {
        if self.previous_camera != Some(matrix) {
            queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(&matrix));
            self.previous_camera = Some(matrix);
        }
    }

    fn update_gizmo(&mut self, queue: &wgpu::Queue, editor: &Editor, size: [f32; 2]) {
        let vertices = gizmo_geometry(editor, size);
        self.gizmo_count = vertices.len() as u32;
        if !vertices.is_empty() {
            queue.write_buffer(&self.gizmo_vertices, 0, bytemuck::cast_slice(&vertices));
        }
    }
}
impl Renderer {
    #[cfg(not(target_os = "macos"))]
    pub async fn new(window: Arc<tauri::Window>) -> Result<Self, String> {
        let size = window.inner_size().map_err(|e| e.to_string())?;
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window).map_err(|e| e.to_string())?;
        Self::from_surface(instance, surface, size.width, size.height).await
    }
    #[cfg(target_os = "macos")]
    pub async unsafe fn from_metal_layer(
        layer: *mut std::ffi::c_void,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        // Caller owns a live CAMetalLayer on the main thread. Metal's Surface retains it.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))
        }
        .map_err(|e| e.to_string())?;
        Self::from_surface(instance, surface, width, height).await
    }
    async fn from_surface(
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(|e| e.to_string())?;
        let config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or("No surface configuration")?;
        surface.configure(&device, &config);
        let scene = GpuScene::new(&device, config.format);
        let depth = depth_view(&device, config.width, config.height);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            depth,
            scene,
            views: ViewLayout::default(),
            ui_scale: 1.,
            ipr: None,
            ipr_error: None,
            render_history: None,
            history_capture_pending: Default::default(),
            ipr_in_flight: Default::default(),
        })
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        if w > 0 && h > 0 && (w != self.config.width || h != self.config.height) {
            self.config.width = w;
            self.config.height = h;
            self.depth = depth_view(&self.device, w, h);
            self.surface.configure(&self.device, &self.config);
        }
    }
    pub fn set_views(&mut self, views: ViewLayout) {
        self.views = views;
        if !views.supports_ipr() {
            self.ipr = None;
        }
    }

    pub fn set_ipr(&mut self, enabled: bool) -> Result<(), String> {
        if enabled && !self.views.supports_ipr() {
            return Err("IPR requires a single perspective or camera view / IPRは透視またはカメラの1画面で利用できます / IPR 需要单个透视或相机视图".into());
        }
        self.ipr_error = None;
        if enabled && self.ipr.is_none() {
            self.ipr = Some(crate::ipr::Ipr::new(&self.device, self.config.format)?);
        } else if !enabled {
            self.ipr = None;
        }
        Ok(())
    }

    pub fn advance_ipr(&mut self, editor: &Editor) -> Result<(), String> {
        if self
            .render_history
            .as_ref()
            .is_some_and(crate::render_history::History::comparing)
        {
            return Ok(());
        }
        if self.ipr.as_ref().is_some_and(|ipr| ipr.needs_tick(editor)) {
            self.draw(editor)?;
        }
        Ok(())
    }

    pub fn set_ipr_denoise(&mut self, enabled: bool) -> Result<(), String> {
        let ipr = self.ipr.as_mut().ok_or("IPR is not active")?;
        ipr.set_denoise(enabled);
        Ok(())
    }

    pub fn set_ipr_display(&mut self, display: crate::ipr::Display) -> Result<(), String> {
        self.ipr
            .as_mut()
            .ok_or("IPR is not active")?
            .set_display(display)
    }

    pub fn set_ipr_region(&mut self, region: Option<[f32; 4]>) -> Result<(), String> {
        self.ipr
            .as_mut()
            .ok_or("IPR is not active")?
            .set_region(region)
    }

    pub fn begin_ipr_export(&self, editor: &Editor) -> Result<crate::ipr::Readback, String> {
        self.ipr
            .as_ref()
            .ok_or("IPR is not active / IPRが停止しています / IPR 未运行")?
            .begin_export(&self.device, &self.queue, editor)
    }

    pub fn ipr_export_is_current(&self, editor: &Editor, fence: &crate::ipr::ExportFence) -> bool {
        self.ipr
            .as_ref()
            .is_some_and(|ipr| ipr.export_is_current(editor, fence))
    }

    pub fn render_history_action(
        &mut self,
        editor: &Editor,
        action: crate::render_history::Action,
        visible: bool,
    ) -> Result<crate::render_history::Status, String> {
        use crate::render_history::{Action, History};
        use std::sync::atomic::Ordering;
        match action {
            Action::Get => {}
            Action::Capture => {
                if self.render_history.as_ref().is_some_and(History::comparing) {
                    return Err("Return to live IPR to capture / IPR表示に戻ってから記録してください / 请返回实时 IPR 后再记录".into());
                }
                self.device
                    .poll(wgpu::PollType::Poll)
                    .map_err(|e| e.to_string())?;
                if self.history_capture_pending.load(Ordering::Acquire) {
                    return Err(
                        "Render View is recording / Render Viewに記録中です / 渲染视图正在记录"
                            .into(),
                    );
                }
                let ipr = self.ipr.as_ref().ok_or("IPR is not active")?;
                let mut encoder = self.device.create_command_encoder(&Default::default());
                let source = ipr.encode_history(editor, &mut encoder)?;
                if self.render_history.is_none() {
                    self.render_history = Some(History::new(&self.device, self.config.format)?);
                }
                self.render_history
                    .as_mut()
                    .unwrap()
                    .record(&self.device, &mut encoder, source)?;
                self.history_capture_pending.store(true, Ordering::Release);
                self.queue.submit([encoder.finish()]);
                let pending = self.history_capture_pending.clone();
                self.queue
                    .on_submitted_work_done(move || pending.store(false, Ordering::Release));
            }
            Action::Show { left, right } => {
                self.render_history
                    .as_mut()
                    .ok_or("Render View history is empty")?
                    .show([left, right])?;
                if visible {
                    self.draw(editor)?;
                }
            }
            Action::Live => {
                if let Some(history) = self.render_history.as_mut() {
                    history.live();
                }
                if visible {
                    self.draw(editor)?;
                }
            }
            Action::Remove { id } => {
                if let Some(history) = self.render_history.as_mut() {
                    history.remove(id);
                }
                if visible {
                    self.draw(editor)?;
                }
            }
        }
        Ok(self
            .render_history
            .as_ref()
            .map_or_else(Default::default, History::status))
    }

    pub fn ipr_status(&self) -> crate::ipr::Status {
        if let Some(ipr) = &self.ipr {
            return ipr.status();
        }
        crate::ipr::Status {
            error: self.ipr_error.clone(),
            ..Default::default()
        }
    }

    pub fn draw(&mut self, editor: &Editor) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        let comparing = self
            .render_history
            .as_ref()
            .is_some_and(crate::render_history::History::comparing);
        if self.ipr.is_some() && !comparing {
            self.device
                .poll(wgpu::PollType::Poll)
                .map_err(|e| e.to_string())?;
            if self.ipr_in_flight.load(Ordering::Acquire) {
                // Do not enqueue another sample. The next draw snapshots the latest edit.
                return Ok(());
            }
            if let Err(error) = self.ipr.as_mut().unwrap().sync(&self.device, editor) {
                self.ipr_error = Some(error);
                self.ipr = None;
            }
        }

        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                self.surface
                    .get_current_texture()
                    .map_err(|e| e.to_string())?
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(()),
            Err(err) => return Err(err.to_string()),
        };
        if comparing {
            let view = frame.texture.create_view(&Default::default());
            let mut encoder = self.device.create_command_encoder(&Default::default());
            if let Some(history) = &self.render_history {
                history.encode(&mut encoder, &view, [self.config.width, self.config.height]);
            }
            self.queue.submit([encoder.finish()]);
            frame.present();
            return Ok(());
        }
        if let Some(ipr) = &mut self.ipr {
            let view = frame.texture.create_view(&Default::default());
            let mut encoder = self.device.create_command_encoder(&Default::default());
            // Present only a completed film after checking that it still matches the editor.
            ipr.encode_display(
                &self.queue,
                &mut encoder,
                &view,
                [self.config.width, self.config.height],
            );
            self.queue.submit([encoder.finish()]);
            frame.present();
            let mut compute = self.device.create_command_encoder(&Default::default());
            if ipr.encode_sample(&self.queue, &mut compute) {
                self.ipr_in_flight.store(true, Ordering::Release);
                self.queue.submit([compute.finish()]);
                let flight = self.ipr_in_flight.clone();
                self.queue
                    .on_submitted_work_done(move || flight.store(false, Ordering::Release));
            }
            return Ok(());
        }
        let panes: Vec<_> = self
            .views
            .panes(self.config.width, self.config.height)
            .collect();
        self.scene
            .update_geometry(&self.device, &self.queue, editor);
        for (slot, (kind, [_, _, width, height])) in panes.iter().copied().enumerate() {
            let view = &mut self.scene.views[slot];
            view.upload_camera(
                &self.queue,
                Projection::for_view(editor, kind).matrix(width as f32 / height as f32),
            );
            if kind == ViewKind::Perspective {
                view.update_gizmo(
                    &self.queue,
                    editor,
                    [width as f32 / self.ui_scale, height as f32 / self.ui_scale],
                );
            } else {
                view.gizmo_count = 0;
            }
        }
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.scene.encode(&mut encoder, &view, &self.depth, &panes);
        self.queue.submit([encoder.finish()]);
        frame.present();
        Ok(())
    }
}

fn gizmo_geometry(editor: &Editor, size: [f32; 2]) -> Vec<Vertex> {
    use crate::gizmo::{handles, Handle, Tool};
    let handles = handles(editor, size);
    let mut vertices = Vec::with_capacity(if editor.tool == Tool::Rotate {
        1536
    } else {
        128
    });
    let mut triangle = |points: [[f32; 2]; 3], color| {
        vertices.extend(points.map(|p| Vertex {
            position: [p[0] / size[0] * 2. - 1., 1. - p[1] / size[1] * 2., 0.],
            edge_a: color,
            edge_b: [0.; 3],
        }));
    };
    let active = editor.transform_drag.as_ref().map(|drag| drag.handle);
    let color = |handle| {
        if active == Some(handle) {
            [1., 0.8, 0.08]
        } else {
            match handle {
                Handle::Axis(0) | Handle::Plane(0) => [0.9, 0.07, 0.05],
                Handle::Axis(1) | Handle::Plane(1) => [0.12, 0.8, 0.12],
                Handle::Axis(_) | Handle::Plane(_) => [0.08, 0.32, 1.],
                Handle::Screen => [0.9; 3],
            }
        }
    };
    if let Some(handles) = handles {
        if handles.tool == Tool::Rotate {
            for ring in &handles.rings {
                for segment in ring.points.windows(2) {
                    let (Some(a), Some(b)) = (segment[0], segment[1]) else {
                        continue;
                    };
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let length = d[0].hypot(d[1]);
                    if length < 0.1 {
                        continue;
                    }
                    let side = [-d[1] / length, d[0] / length];
                    let offset =
                        |p: [f32; 2], sign: f32| std::array::from_fn(|i| p[i] + side[i] * sign);
                    triangle(
                        [offset(a, -1.), offset(b, -1.), offset(b, 1.)],
                        color(ring.handle),
                    );
                    triangle(
                        [offset(a, -1.), offset(b, 1.), offset(a, 1.)],
                        color(ring.handle),
                    );
                }
            }
        } else {
            for plane in &handles.planes {
                let [a, b, c, d] = plane.corners;
                let handle = Handle::Plane(plane.normal);
                let color = color(handle).map(|v| {
                    if active == Some(handle) {
                        v
                    } else {
                        v * 0.65 + 0.12
                    }
                });
                triangle([a, b, c], color);
                triangle([a, c, d], color);
            }
            for i in 0..3 {
                let Some(tip) = handles.tips[i] else {
                    continue;
                };
                let o = handles.origin;
                let delta = [tip[0] - o[0], tip[1] - o[1]];
                let length = delta[0].hypot(delta[1]);
                let dir = delta.map(|v| v / length);
                let side = [-dir[1], dir[0]];
                let at = |distance: f32, offset: f32| {
                    std::array::from_fn(|j| o[j] + dir[j] * distance + side[j] * offset)
                };
                let end = length - if handles.tool == Tool::Scale { 4. } else { 11. };
                let c = color(Handle::Axis(i));
                triangle([at(7., -1.5), at(end, -1.5), at(end, 1.5)], c);
                triangle([at(7., -1.5), at(end, 1.5), at(7., 1.5)], c);
                if handles.tool == Tool::Scale {
                    let [x, y] = tip;
                    triangle([[x - 4., y - 4.], [x + 4., y - 4.], [x + 4., y + 4.]], c);
                    triangle([[x - 4., y - 4.], [x + 4., y + 4.], [x - 4., y + 4.]], c);
                } else {
                    triangle([tip, at(length - 13., -5.5), at(length - 13., 5.5)], c);
                }
            }
            let [x, y] = handles.origin;
            let c = color(Handle::Screen);
            triangle([[x - 5., y - 5.], [x + 5., y - 5.], [x + 5., y + 5.]], c);
            triangle([[x - 5., y - 5.], [x + 5., y + 5.], [x - 5., y + 5.]], c);
        }
    }
    if let Some((source, target)) = editor
        .transform_drag
        .as_ref()
        .and_then(|d| d.vertex_markers)
    {
        // A cyan source square and yellow target diamond remain legible over shaded meshes.
        for (point, radius, c, diamond) in [(source, 5., [0.1, 1., 1.], false)]
            .into_iter()
            .chain(target.map(|p| (p, 8., [1., 0.8, 0.08], true)))
        {
            let corners = if diamond {
                [
                    [point[0], point[1] - radius],
                    [point[0] + radius, point[1]],
                    [point[0], point[1] + radius],
                    [point[0] - radius, point[1]],
                ]
            } else {
                [
                    [point[0] - radius, point[1] - radius],
                    [point[0] + radius, point[1] - radius],
                    [point[0] + radius, point[1] + radius],
                    [point[0] - radius, point[1] + radius],
                ]
            };
            for i in 0..4 {
                let a = corners[i];
                let b = corners[(i + 1) % 4];
                let delta = [b[0] - a[0], b[1] - a[1]];
                let length = delta[0].hypot(delta[1]);
                let side = [-delta[1] / length, delta[0] / length];
                let at = |p: [f32; 2], sign: f32| std::array::from_fn(|j| p[j] + side[j] * sign);
                triangle([at(a, -1.), at(b, -1.), at(b, 1.)], c);
                triangle([at(a, -1.), at(b, 1.), at(a, 1.)], c);
            }
        }
    }
    vertices
}

pub(crate) fn world_point(matrix: Matrix, point: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| matrix[3][i] + (0..3).map(|j| matrix[j][i] * point[j]).sum::<f32>())
}
fn object_bounds(editor: &Editor, object: &Object) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for mirrored in [false, true]
        .into_iter()
        .take(if object.evaluated_mirror() { 2 } else { 1 })
    {
        let matrix = model_matrix(object, mirrored);
        for point in object_geometry(editor, object).iter().flatten() {
            let point = world_point(matrix, *point);
            for i in 0..3 {
                min[i] = min[i].min(point[i]);
                max[i] = max[i].max(point[i]);
            }
        }
    }
    (min, max)
}
pub fn frame_selection(editor: &mut Editor, aspect: f32) -> Result<(), String> {
    if !aspect.is_finite() || !(0.01..=100.).contains(&aspect) {
        return Err("Invalid viewport aspect".into());
    }
    if let Some(object) = editor
        .document
        .selected
        .and_then(|id| editor.indexed_object(id).map(|(_, o)| o))
    {
        let (min, max) = object_bounds(editor, object);
        let target = std::array::from_fn(|i| (min[i] + max[i]) * 0.5);
        let radius = (dot(sub(max, min), sub(max, min)).sqrt() * 0.5).max(0.01);
        let half_fov = (aspect.min(1.) / 1.8).atan();
        editor.camera_target = target;
        editor.distance = (radius / half_fov.sin() * 1.15).clamp(0.05, 50000.);
    }
    Ok(())
}
pub fn pick(editor: &Editor, x: f32, y: f32, aspect: f32) -> Result<Option<u64>, String> {
    pick_in_view(editor, ViewKind::Perspective, x, y, aspect)
}
pub fn pick_in_view(
    editor: &Editor,
    view: ViewKind,
    x: f32,
    y: f32,
    aspect: f32,
) -> Result<Option<u64>, String> {
    if ![x, y, aspect].iter().all(|v| v.is_finite())
        || x.abs() > 1.
        || y.abs() > 1.
        || !(0.01..=100.).contains(&aspect)
    {
        return Err("Invalid pick coordinates".into());
    }
    let projection = Projection::for_view(editor, view);
    let (eye, ray) = projection.ray(x, y, aspect);
    let mut closest = f32::INFINITY;
    let mut hit = None;
    // On click only. Geometry stays cached in Rust; broad-phase spatial acceleration is a later step.
    for object in editor
        .document
        .objects
        .iter()
        .filter(|o| editor.document.object_visible(o))
    {
        for mirrored in [false, true]
            .into_iter()
            .take(if object.evaluated_mirror() { 2 } else { 1 })
        {
            let center = [
                if mirrored {
                    -object.position[0]
                } else {
                    object.position[0]
                },
                object.position[1],
                object.position[2],
            ];
            // Frobenius norm bounds the stretch even for sheared objects.
            let radius = crate::affine::linear_basis(object)
                .iter()
                .flatten()
                .map(|v| v * v)
                .sum::<f32>()
                .sqrt()
                * match object.kind.as_str() {
                    "sphere" => 0.5,
                    "plane" => 1.5,
                    _ => 0.867,
                };
            let to_center = sub(center, eye);
            let along_ray = dot(to_center, ray);
            let perpendicular = cross(to_center, ray);
            if !object.uses_mesh_asset()
                && (along_ray + radius < 0. || dot(perpendicular, perpendicular) > radius * radius)
            {
                continue;
            }
            let matrix = model_matrix(object, mirrored);
            for face in object_geometry(editor, object) {
                let [a, b, c] = face.map(|p| world_point(matrix, p));
                let ab = sub(b, a);
                let ac = sub(c, a);
                let h = cross(ray, ac);
                let det = dot(ab, h);
                if det.abs() < 1e-8 {
                    continue;
                }
                let inv = 1. / det;
                let s = sub(eye, a);
                let u = dot(s, h) * inv;
                if !(0. ..=1.).contains(&u) {
                    continue;
                }
                let q = cross(s, ab);
                let v = dot(ray, q) * inv;
                if v < 0. || u + v > 1. {
                    continue;
                }
                let t = dot(ac, q) * inv;
                let depth = t * dot(ray, projection.forward);
                if depth >= projection.near && depth <= projection.far && t < closest {
                    closest = t;
                    hit = Some(object.id);
                }
            }
        }
    }
    Ok(hit)
}
// Preserve the existing degree-based X, then Y, then Z rotation contract.
// ThreeX's Euler composition is not imported: its contract differs for compound rotations.
pub(crate) fn model_matrix(object: &Object, mirrored: bool) -> Matrix {
    let mut matrix = [[0.; 4]; 4];
    let basis = crate::affine::linear_basis(object);
    for (axis, column) in matrix.iter_mut().take(3).enumerate() {
        let mut p = basis[axis];
        if mirrored {
            p[0] = -p[0];
        }
        column[..3].copy_from_slice(&p);
    }
    matrix[3] = [
        if mirrored {
            -object.position[0]
        } else {
            object.position[0]
        },
        object.position[1],
        object.position[2],
        1.,
    ];
    matrix
}
pub fn camera_basis(editor: &Editor) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
    let offset = [
        editor.distance * editor.pitch.cos() * editor.yaw.sin(),
        editor.distance * editor.pitch.sin(),
        editor.distance * editor.pitch.cos() * editor.yaw.cos(),
    ];
    let eye = std::array::from_fn(|i| editor.camera_target[i] + offset[i]);
    let forward = normalize(offset.map(|v| -v));
    let right = normalize(cross(forward, [0., 1., 0.]));
    let up = cross(right, forward);
    (eye, right, up, forward)
}
#[cfg(test)]
fn camera_matrix(editor: &Editor, aspect: f32) -> Matrix {
    Projection::for_view(editor, ViewKind::Perspective).matrix(aspect)
}

pub fn navigation_axes(editor: &Editor, view: ViewKind) -> ([f32; 3], [f32; 3]) {
    let projection = Projection::for_view(editor, view);
    (projection.right, projection.up)
}

struct Projection {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    near: f32,
    far: f32,
    half_height: f32,
    orthographic: bool,
}

impl Projection {
    fn for_view(editor: &Editor, view: ViewKind) -> Self {
        if view == ViewKind::Camera {
            let config = &editor.document.render;
            if let Some(camera) = config
                .settings
                .camera_id
                .and_then(|id| config.cameras.get(&id))
            {
                let direction = sub(camera.target, camera.position);
                let distance = dot(direction, direction).sqrt();
                let forward = normalize(direction);
                let up_axis = if forward[1].abs() > 0.999 {
                    [0., 0., 1.]
                } else {
                    [0., 1., 0.]
                };
                let right = normalize(cross(forward, up_axis));
                return Self {
                    eye: camera.position,
                    right,
                    up: cross(right, forward),
                    forward,
                    near: (distance * 0.1).min(0.1),
                    far: (distance * 4.).max(100.),
                    half_height: (camera.vertical_fov_degrees.to_radians() * 0.5).tan(),
                    orthographic: false,
                };
            }
        }
        let axes = match view {
            ViewKind::Top => Some(([1., 0., 0.], [0., 0., -1.], [0., -1., 0.])),
            ViewKind::Front => Some(([1., 0., 0.], [0., 1., 0.], [0., 0., -1.])),
            ViewKind::Side => Some(([0., 0., -1.], [0., 1., 0.], [-1., 0., 0.])),
            _ => None,
        };
        if let Some((right, up, forward)) = axes {
            let depth = (editor.distance * 4.).max(1000.);
            return Self {
                eye: std::array::from_fn(|i| editor.camera_target[i] - forward[i] * depth),
                right,
                up,
                forward,
                near: 0.,
                far: 2. * depth,
                half_height: editor.distance / 1.8,
                orthographic: true,
            };
        }
        let (eye, right, up, forward) = camera_basis(editor);
        Self {
            eye,
            right,
            up,
            forward,
            near: (editor.distance * 0.1).min(0.1),
            far: (editor.distance * 4.).max(100.),
            half_height: 1. / 1.8,
            orthographic: false,
        }
    }

    fn ray(&self, x: f32, y: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        let offset: [f32; 3] = std::array::from_fn(|i| {
            self.half_height * (self.right[i] * x * aspect + self.up[i] * y)
        });
        if self.orthographic {
            (
                std::array::from_fn(|i| self.eye[i] + offset[i]),
                self.forward,
            )
        } else {
            (
                self.eye,
                normalize(std::array::from_fn(|i| self.forward[i] + offset[i])),
            )
        }
    }

    fn matrix(&self, aspect: f32) -> Matrix {
        let x = 1. / (self.half_height * aspect);
        let y = 1. / self.half_height;
        let z = if self.orthographic { 1. } else { self.far } / (self.far - self.near);
        let mut matrix = [[0.; 4]; 4];
        for (i, column) in matrix.iter_mut().take(3).enumerate() {
            *column = [
                self.right[i] * x,
                self.up[i] * y,
                self.forward[i] * z,
                if self.orthographic {
                    0.
                } else {
                    self.forward[i]
                },
            ];
        }
        let depth = dot(self.eye, self.forward);
        matrix[3] = [
            -dot(self.eye, self.right) * x,
            -dot(self.eye, self.up) * y,
            (-depth - self.near) * z,
            if self.orthographic { 1. } else { -depth },
        ];
        matrix
    }
}
#[derive(Clone, Copy, PartialEq)]
struct TransformKey {
    position: [f32; 3],
    rotation: [f32; 3],
    scale: [f32; 3],
    shear: [f32; 3],
}
impl From<&Object> for TransformKey {
    fn from(object: &Object) -> Self {
        Self {
            position: object.position,
            rotation: object.rotation,
            scale: object.scale,
            shear: object.shear,
        }
    }
}
#[derive(Default)]
struct InstanceCache {
    transforms: HashMap<u64, (TransformKey, [Matrix; 2])>,
}
impl InstanceCache {
    // No document revision assumption: safe for Undo, file replacement and reused IDs.
    fn build(&mut self, editor: &Editor) -> ([Vec<Instance>; 3], usize) {
        let ids: HashSet<u64> = editor.document.objects.iter().map(|o| o.id).collect();
        self.transforms.retain(|id, _| ids.contains(id));
        let mut rebuilt = 0;
        let mut groups: [Vec<Instance>; 3] = Default::default();
        for object in editor
            .document
            .objects
            .iter()
            .filter(|o| editor.document.object_visible(o) && !o.uses_mesh_asset())
        {
            let key = TransformKey::from(object);
            let cached = self.transforms.entry(object.id).or_insert_with(|| {
                rebuilt += 1;
                (
                    key,
                    [model_matrix(object, false), model_matrix(object, true)],
                )
            });
            if cached.0 != key {
                cached.0 = key;
                cached.1 = [model_matrix(object, false), model_matrix(object, true)];
                rebuilt += 1;
            }
            let index = match object.kind.as_str() {
                "sphere" => 1,
                "plane" => 2,
                _ => 0,
            };
            let color = if editor.document.selected == Some(object.id) {
                [0.65, 0.79, 0.45, 1.]
            } else {
                [0.58, 0.62, 0.67, 1.]
            };
            for mirrored in 0..=usize::from(object.evaluated_mirror()) {
                groups[index].push(Instance {
                    model: cached.1[mirrored],
                    color,
                });
            }
        }
        (groups, rebuilt)
    }
}
fn shape_batch(object: &Object) -> usize {
    match object.kind.as_str() {
        "sphere" => 1,
        "plane" => 2,
        _ => 0,
    }
}
#[derive(Default)]
struct IncrementalInstances {
    base: InstanceCache,
    groups: [Vec<Instance>; 3],
    // ID -> (shape batch, first instance, instance count).
    slots: HashMap<u64, (usize, usize, usize)>,
    owners: [Vec<u64>; 3],
    revision: Option<u64>,
}
struct InstanceUpdate {
    full: bool,
    ranges: [Vec<Range<usize>>; 3],
    visited: usize,
}
impl IncrementalInstances {
    fn repair_slots(&mut self, batch: usize, start: usize) {
        for index in start..self.owners[batch].len() {
            let id = self.owners[batch][index];
            if index == 0 || self.owners[batch][index - 1] != id {
                self.slots.get_mut(&id).unwrap().1 = index;
            }
        }
    }
    fn update(&mut self, editor: &Editor) -> InstanceUpdate {
        let mut update = InstanceUpdate {
            full: false,
            ranges: Default::default(),
            visited: 0,
        };
        if self.revision == Some(editor.render_revision) {
            return update;
        }
        let full = self.revision.is_none()
            || self.revision.is_some_and(|revision| {
                revision > editor.render_revision
                    || editor
                        .render_changes
                        .front()
                        .is_none_or(|(first, _)| revision + 1 < *first)
                    || editor
                        .render_changes
                        .iter()
                        .any(|(r, change)| *r > revision && matches!(change, RenderChange::Reset))
            });
        if full {
            self.groups = self.base.build(editor).0;
            self.slots.clear();
            self.owners = Default::default();
            let mut offsets = [0; 3];
            for object in &editor.document.objects {
                update.visited += 1;
                if !editor.document.object_visible(object) || object.uses_mesh_asset() {
                    continue;
                }
                let batch = match object.kind.as_str() {
                    "sphere" => 1,
                    "plane" => 2,
                    _ => 0,
                };
                let count = 1 + usize::from(object.evaluated_mirror());
                self.slots.insert(object.id, (batch, offsets[batch], count));
                self.owners[batch].extend(std::iter::repeat_n(object.id, count));
                offsets[batch] += count;
            }
            update.full = true;
        } else {
            let revision = self.revision.unwrap();
            let mut ids = HashSet::new();
            for (r, change) in &editor.render_changes {
                if *r > revision {
                    if let RenderChange::Objects(changed) = change {
                        ids.extend(changed);
                    }
                }
            }
            // Remove vanished/moved/resized slots first so ordering searches see only live IDs.
            let mut dirty: [Vec<Range<usize>>; 3] = Default::default();
            let mut structural_start: [Option<usize>; 3] = [None; 3];
            for &id in &ids {
                if let Some(&(batch, start, count)) = self.slots.get(id) {
                    let desired = editor
                        .indexed_object(*id)
                        .filter(|(_, o)| editor.document.object_visible(o) && !o.uses_mesh_asset());
                    let same = desired.is_some_and(|(index, o)| {
                        let left = start.checked_sub(1).map(|i| self.owners[batch][i]);
                        let right = self.owners[batch].get(start + count).copied();
                        let ordered = left.is_none_or(|id| {
                            editor.indexed_object(id).is_some_and(|(i, _)| i < index)
                        }) && right.is_none_or(|id| {
                            editor.indexed_object(id).is_some_and(|(i, _)| i > index)
                        });
                        shape_batch(o) == batch
                            && 1 + usize::from(o.evaluated_mirror()) == count
                            && ordered
                    });
                    if !same {
                        self.groups[batch].drain(start..start + count);
                        self.owners[batch].drain(start..start + count);
                        self.slots.remove(id);
                        self.repair_slots(batch, start);
                        structural_start[batch] =
                            Some(structural_start[batch].map_or(start, |old| old.min(start)));
                        dirty[batch].push(start..self.groups[batch].len());
                    }
                }
            }
            for id in ids {
                update.visited += 1;
                let Some((index, object)) = editor.indexed_object(*id) else {
                    self.base.transforms.remove(id);
                    continue;
                };
                if !editor.document.object_visible(object) || object.uses_mesh_asset() {
                    continue;
                }
                let key = TransformKey::from(object);
                let cached = self.base.transforms.entry(*id).or_insert_with(|| {
                    (
                        key,
                        [model_matrix(object, false), model_matrix(object, true)],
                    )
                });
                if cached.0 != key {
                    *cached = (
                        key,
                        [model_matrix(object, false), model_matrix(object, true)],
                    );
                }
                let color = if editor.document.selected == Some(object.id) {
                    [0.65, 0.79, 0.45, 1.]
                } else {
                    [0.58, 0.62, 0.67, 1.]
                };
                let count = 1 + usize::from(object.evaluated_mirror());
                let values: Vec<Instance> = (0..count)
                    .map(|mirror| Instance {
                        model: cached.1[mirror],
                        color,
                    })
                    .collect();
                if let Some(&(batch, start, _)) = self.slots.get(id) {
                    for (offset, value) in values.into_iter().enumerate() {
                        if self.groups[batch][start + offset] != value {
                            self.groups[batch][start + offset] = value;
                            dirty[batch].push(start + offset..start + offset + 1);
                        }
                    }
                } else {
                    let batch = shape_batch(object);
                    let start = self.owners[batch]
                        .partition_point(|owner| editor.indexed_object(*owner).unwrap().0 < index);
                    self.groups[batch].splice(start..start, values);
                    self.owners[batch].splice(start..start, std::iter::repeat_n(*id, count));
                    self.slots.insert(*id, (batch, start, count));
                    self.repair_slots(batch, start);
                    structural_start[batch] =
                        Some(structural_start[batch].map_or(start, |old| old.min(start)));
                    dirty[batch].push(start..self.groups[batch].len());
                }
            }
            for (batch, ranges) in dirty.iter_mut().enumerate() {
                if let Some(start) = structural_start[batch] {
                    ranges.push(start..self.groups[batch].len());
                }
                // Structural edits can extend the tail after an earlier removal/insertion.
                // All slots after the earliest structural offset are conservatively dirty.
                ranges.sort_unstable_by_key(|range| range.start);
                for range in ranges.iter() {
                    let range = range.start.min(self.groups[batch].len())
                        ..range.end.min(self.groups[batch].len());
                    if range.is_empty() {
                        continue;
                    }
                    if let Some(last) = update.ranges[batch]
                        .last_mut()
                        .filter(|last| last.end >= range.start)
                    {
                        last.end = last.end.max(range.end);
                    } else {
                        update.ranges[batch].push(range);
                    }
                }
            }
        }
        self.revision = Some(editor.render_revision);
        update
    }
}
#[cfg(test)]
fn scene_instances(editor: &Editor) -> [Vec<Instance>; 3] {
    InstanceCache::default().build(editor).0
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(0.00001);
    a.map(|v| v / l)
}
type Face = [[f32; 3]; 3];
pub(crate) fn object_geometry<'a>(editor: &'a Editor, object: &'a Object) -> &'a [Face] {
    if object.uses_mesh_asset() {
        editor
            .document
            .evaluated_mesh(object)
            .map(|mesh| mesh.triangles.as_slice())
            .unwrap_or(&[])
    } else {
        geometry(&object.kind)
    }
}

static SUBDIVIDED: [OnceLock<Arc<crate::mesh::Mesh>>; 3] = [const { OnceLock::new() }; 3];

pub(crate) fn is_subdivided_asset(address: usize) -> bool {
    SUBDIVIDED
        .iter()
        .filter_map(OnceLock::get)
        .any(|mesh| Arc::as_ptr(mesh) as usize == address)
}

pub(crate) fn subdivided_primitive(kind: &str) -> &'static Arc<crate::mesh::Mesh> {
    let cache = &SUBDIVIDED[match kind {
        "sphere" => 1,
        "plane" => 2,
        _ => 0,
    }];
    cache.get_or_init(|| {
        Arc::new(crate::mesh::Mesh {
            triangles: crate::mesh::subdivide_midpoints(geometry(kind)),
            edge_mask: None,
            color: [0.58, 0.62, 0.67],
            source: crate::mesh::Source {
                origin: String::new(),
                revision: String::new(),
                license: String::new(),
            },
            prim_path: String::new(),
        })
    })
}
pub(crate) fn geometry(kind: &str) -> &'static [Face] {
    static CUBE: OnceLock<Vec<Face>> = OnceLock::new();
    static SPHERE: OnceLock<Vec<Face>> = OnceLock::new();
    static PLANE: OnceLock<Vec<Face>> = OnceLock::new();
    let cache = match kind {
        "sphere" => &SPHERE,
        "plane" => &PLANE,
        _ => &CUBE,
    };
    cache.get_or_init(|| build_geometry(kind))
}
fn build_geometry(kind: &str) -> Vec<Face> {
    if kind == "plane" {
        return vec![
            [[-1., -0.5, -1.], [1., -0.5, -1.], [1., -0.5, 1.]],
            [[-1., -0.5, -1.], [1., -0.5, 1.], [-1., -0.5, 1.]],
        ];
    }
    if kind == "sphere" {
        let mut f = vec![];
        let point = |u: f32, v: f32| {
            let a = u * std::f32::consts::TAU;
            let b = v * std::f32::consts::PI;
            [
                0.5 * b.sin() * a.cos(),
                0.5 * b.cos(),
                0.5 * b.sin() * a.sin(),
            ]
        };
        for i in 0..24 {
            for j in 0..16 {
                let a = point(i as f32 / 24., j as f32 / 16.);
                let b = point((i + 1) as f32 / 24., j as f32 / 16.);
                let c = point((i + 1) as f32 / 24., (j + 1) as f32 / 16.);
                let d = point(i as f32 / 24., (j + 1) as f32 / 16.);
                f.extend([[a, b, c], [a, c, d]]);
            }
        }
        return f;
    }
    let p = [
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ];
    [
        [0, 1, 2, 3],
        [4, 7, 6, 5],
        [0, 4, 5, 1],
        [3, 2, 6, 7],
        [0, 3, 7, 4],
        [1, 5, 6, 2],
    ]
    .into_iter()
    .flat_map(|[a, b, c, d]| [[p[a], p[b], p[c]], [p[a], p[c], p[d]]])
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transform(m: Matrix, p: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|row| (0..4).map(|col| m[col][row] * p[col]).sum())
    }
    fn close(a: [f32; 4], b: [f32; 4]) {
        for (a, b) in a.into_iter().zip(b) {
            assert!((a - b).abs() < 0.0001, "{a} != {b}");
        }
    }
    #[test]
    fn viewport_pick_rays_match_each_view_projection() {
        let mut editor = Editor::new();
        let render = Arc::make_mut(&mut editor.document.render);
        render.settings.camera_id = Some(1);
        render.cameras.insert(
            1,
            crate::render_scene::RenderCamera {
                position: [2., 1., 5.],
                target: [0.; 3],
                vertical_fov_degrees: 28.,
            },
        );
        for view in [
            ViewKind::Perspective,
            ViewKind::Top,
            ViewKind::Front,
            ViewKind::Side,
            ViewKind::Camera,
        ] {
            let projection = Projection::for_view(&editor, view);
            let aspect = 1.5;
            let (origin, ray) = projection.ray(0.6, -0.35, aspect);
            let world = std::array::from_fn(|i| if i == 3 { 1. } else { origin[i] + 6. * ray[i] });
            let clip = transform(projection.matrix(aspect), world);
            assert!((clip[0] / clip[3] - 0.6).abs() < 0.0001, "{view:?}");
            assert!((clip[1] / clip[3] + 0.35).abs() < 0.0001, "{view:?}");
            assert_eq!(
                pick_in_view(&editor, view, 0., 0., aspect).unwrap(),
                Some(1)
            );
        }
        assert_eq!(
            Projection::for_view(&editor, ViewKind::Camera).eye,
            [2., 1., 5.]
        );
    }

    #[test]
    fn model_preserves_compound_rotation_negative_scale_and_world_mirror() {
        let mut o = Editor::new().document.objects[0].clone();
        o.position = [2., -1., 3.];
        o.rotation = [31., -47., 73.];
        o.scale = [-2., 0.5, 3.];
        for p in [[0., 0., 0.], [0.5, -0.5, 0.5], [-1., 2., -3.]] {
            let mut expected = p;
            for (v, scale) in expected.iter_mut().zip(o.scale) {
                *v *= scale;
            }
            // Reference the previous per-vertex path, independently of matrix construction.
            for axis in 0..3 {
                let a = (axis + 1) % 3;
                let b = (axis + 2) % 3;
                let (s, c) = o.rotation[axis].to_radians().sin_cos();
                let x = expected[a] * c - expected[b] * s;
                expected[b] = expected[a] * s + expected[b] * c;
                expected[a] = x;
            }
            for (v, t) in expected.iter_mut().zip(o.position) {
                *v += t;
            }
            close(
                transform(model_matrix(&o, false), [p[0], p[1], p[2], 1.]),
                [expected[0], expected[1], expected[2], 1.],
            );
            close(
                transform(model_matrix(&o, true), [p[0], p[1], p[2], 1.]),
                [-expected[0], expected[1], expected[2], 1.],
            );
        }
    }
    #[test]
    fn camera_preserves_projection_across_aspects() {
        let e = Editor::new();
        let eye = [
            e.distance * e.pitch.cos() * e.yaw.sin(),
            e.distance * e.pitch.sin(),
            e.distance * e.pitch.cos() * e.yaw.cos(),
        ];
        let f = normalize(eye.map(|v| -v));
        let r = normalize(cross(f, [0., 1., 0.]));
        let u = cross(r, f);
        for aspect in [0.5, 1., 2.] {
            for p in [[0., 0., 0.], [1., -2., 3.]] {
                let d = sub(p, eye);
                let z = dot(d, f);
                close(
                    transform(camera_matrix(&e, aspect), [p[0], p[1], p[2], 1.]),
                    [
                        dot(d, r) * 1.8 / aspect,
                        dot(d, u) * 1.8,
                        z * 100. / 99.9 - 0.1001,
                        z,
                    ],
                );
            }
        }
    }
    #[test]
    fn modifier_order_survives_save_and_drives_instance_history() {
        use crate::modifier::{Channel, Modifier};

        let mut editor = Editor::new();
        let mut object = editor.document.objects[0].clone();
        let selected = Some(object.id);
        object.modifiers = vec![
            Modifier {
                channel: Channel::Mirror,
                value: false,
                enabled: true,
                source_id: None,
            },
            Modifier {
                channel: Channel::Mirror,
                value: true,
                enabled: true,
                source_id: None,
            },
        ];
        editor
            .edit_span(0, 1, vec![object.clone()], selected)
            .unwrap();
        assert_eq!(scene_instances(&editor)[0].len(), 2);

        let bytes = editor.document.file_bytes().unwrap();
        let loaded: crate::document::Document = serde_json::from_slice(&bytes).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.version, 4);
        assert_eq!(loaded.objects[0].modifiers, object.modifiers);

        object.modifiers.swap(0, 1);
        editor
            .edit_span(0, 1, vec![object.clone()], selected)
            .unwrap();
        assert_eq!(scene_instances(&editor)[0].len(), 1);
        editor.undo();
        assert_eq!(scene_instances(&editor)[0].len(), 2);
        editor.redo();
        assert_eq!(scene_instances(&editor)[0].len(), 1);

        object.modifiers.push(Modifier {
            channel: Channel::Visibility,
            value: false,
            enabled: true,
            source_id: None,
        });
        editor.edit_span(0, 1, vec![object], selected).unwrap();
        assert!(scene_instances(&editor)[0].is_empty());
    }

    #[test]
    fn batches_track_selection_visibility_mirror_and_undo() {
        let mut e = Editor::new();
        let mut next = e.document.clone();
        next.objects[0].mirror = true;
        let mut sphere = next.objects[0].clone();
        sphere.id = 2;
        sphere.kind = "sphere".into();
        sphere.mirror = false;
        let mut plane = sphere.clone();
        plane.id = 3;
        plane.kind = "plane".into();
        plane.visible = false;
        next.objects.extend([sphere, plane]);
        e.commit(next).unwrap();
        let groups = scene_instances(&e);
        assert_eq!(groups.map(|g| g.len()), [2, 1, 0]);
        assert_eq!(scene_instances(&e)[0][0].color, [0.65, 0.79, 0.45, 1.]);
        e.undo();
        assert_eq!(scene_instances(&e).map(|g| g.len()), [1, 0, 0]);
        e.redo();
        assert_eq!(scene_instances(&e).map(|g| g.len()), [2, 1, 0]);
        e.document.objects.clear();
        assert_eq!(scene_instances(&e).map(|g| g.len()), [0, 0, 0]);
    }
    #[test]
    fn primitive_geometry_and_instance_layout() {
        assert_eq!(std::mem::size_of::<Instance>(), 80);
        assert_eq!(std::mem::size_of::<Vertex>(), 36);
        for (kind, count) in [("cube", 12), ("sphere", 768), ("plane", 2)] {
            assert_eq!(geometry(kind).len(), count);
            assert!(std::ptr::eq(geometry(kind), geometry(kind)));
            assert!(geometry(kind)
                .iter()
                .flatten()
                .flatten()
                .all(|v| v.is_finite()));
        }
        for n in [0, 256, 257, 1_000_000] {
            let size = allocation_size(n);
            assert!(size >= n && size.is_power_of_two());
        }
    }
    #[test]
    fn dirty_ranges_cover_edits_compaction_and_regrowth() {
        let base = scene_instances(&Editor::new())[0][0];
        let mut old = vec![base; 8];
        for (index, item) in old.iter_mut().enumerate() {
            item.model[3][0] = index as f32;
        }
        assert_eq!(changed_ranges(&[], &old), vec![0..8]);
        assert!(changed_ranges(&old, &old).is_empty());
        let mut edited = old.clone();
        for index in [1, 2, 5, 7] {
            edited[index].color[0] = 0.1;
        }
        assert_eq!(changed_ranges(&old, &edited), vec![1..3, 5..6, 7..8]);
        let mut simulated = old.clone();
        for range in changed_ranges(&old, &edited) {
            simulated[range.clone()].copy_from_slice(&edited[range]);
        }
        assert!(simulated == edited);
        let mut removed = old.clone();
        removed.remove(2);
        assert_eq!(changed_ranges(&old, &removed), vec![2..7]);
        assert!(changed_ranges(&old, &old[..4]).is_empty());
        assert_eq!(changed_ranges(&old[..4], &old), vec![4..8]);
        assert!(changed_ranges(&old, &[]).is_empty());
        assert_eq!(changed_ranges(&[], &old), vec![0..8]);
    }

    #[test]
    fn camera_only_and_single_object_updates_minimize_instance_writes() {
        let mut editor = Editor::new();
        for id in 2..=10_000 {
            let mut object = editor.document.objects[0].clone();
            object.id = id;
            editor.document.objects.push(object);
        }
        let old = scene_instances(&editor);
        editor.yaw += 0.3;
        editor.frame += 1;
        editor.document.objects[2].name = "Renamed".into();
        let same = scene_instances(&editor);
        assert!(changed_ranges(&old[0], &same[0]).is_empty());
        editor.document.objects[123].position[0] = 2.;
        let new = scene_instances(&editor);
        assert_eq!(changed_ranges(&old[0], &new[0]), vec![123..124]);
        editor.document.selected = Some(editor.document.objects[1].id);
        let selected = scene_instances(&editor);
        assert_eq!(changed_ranges(&new[0], &selected[0]), vec![0..2]);
        editor.document.objects[123].mirror = true;
        let mirrored = scene_instances(&editor);
        assert_eq!(mirrored[0].len(), 10_001);
        assert!(!changed_ranges(&selected[0], &mirrored[0]).is_empty());
    }

    #[test]
    fn matrix_cache_tracks_edits_undo_visibility_and_document_replacement() {
        use crate::editor::Command;
        let mut e = Editor::new();
        let mut cache = InstanceCache::default();
        assert_eq!(cache.build(&e).1, 1);
        e.yaw += 1.;
        e.frame += 1;
        e.document.objects[0].name = "Renamed".into();
        assert_eq!(cache.build(&e).1, 0);
        e.document.selected = None;
        e.document.objects[0].mirror = true;
        assert_eq!(cache.build(&e).1, 0);
        let mut object = e.document.objects[0].clone();
        object.position[0] = 3.;
        e.execute(Command::Update { object }).unwrap();
        assert_eq!(cache.build(&e).1, 1);
        assert_eq!(cache.build(&e).1, 0);
        e.execute(Command::Undo).unwrap();
        assert_eq!(cache.build(&e).1, 1);
        e.execute(Command::Redo).unwrap();
        assert_eq!(cache.build(&e).1, 1);
        e.document.objects[0].visible = false;
        e.document.objects[0].rotation = [15., 30., 45.];
        assert_eq!(cache.build(&e).1, 0);
        e.document.objects[0].visible = true;
        let (groups, rebuilt) = cache.build(&e);
        assert_eq!(rebuilt, 1);
        assert!(groups == scene_instances(&e));
        e.document.objects.clear();
        assert_eq!(cache.build(&e).1, 0);
        assert!(cache.transforms.is_empty());
        e.document = crate::document::Document::default();
        assert_eq!(cache.build(&e).1, 1);
        let mut replacement = e.document.clone();
        replacement.objects[0].scale = [2., -1., 3.];
        e.document = replacement;
        let (groups, rebuilt) = cache.build(&e);
        assert_eq!(rebuilt, 1);
        assert!(groups == scene_instances(&e));
    }

    #[test]
    fn revisions_limit_visits_to_changed_ids_for_ten_thousand_objects() {
        use crate::editor::Command;
        let mut e = Editor::new();
        for id in 2..=10_000 {
            let mut o = e.document.objects[0].clone();
            o.id = id;
            e.document.objects.push(o);
        }
        e.invalidate_document();
        let mut cache = IncrementalInstances::default();
        assert!(cache.update(&e).full);
        e.execute(Command::Camera {
            yaw: 1.,
            pitch: 0.5,
            distance: 7.,
        })
        .unwrap();
        e.execute(Command::SetFrame { frame: 42 }).unwrap();
        assert_eq!(cache.update(&e).visited, 0);
        let mut object = e.document.objects[7000].clone();
        object.position[0] = 3.;
        e.execute(Command::Update { object }).unwrap();
        let result = cache.update(&e);
        assert!(!result.full);
        assert_eq!(result.visited, 1);
        assert_eq!(result.ranges[0], vec![7000..7001]);
        e.execute(Command::Select { id: 2 }).unwrap();
        let result = cache.update(&e);
        assert_eq!(result.visited, 2);
        assert_eq!(result.ranges[0], vec![0..2]);
        let mut object = e.document.objects[7000].clone();
        object.name = "New name".into();
        e.execute(Command::Update { object }).unwrap();
        let result = cache.update(&e);
        assert_eq!(result.visited, 1);
        assert!(result.ranges.iter().all(Vec::is_empty));
        assert!(cache.groups == scene_instances(&e));
        e.execute(Command::Undo).unwrap();
        cache.update(&e);
        assert!(cache.groups == scene_instances(&e));
        e.execute(Command::Undo).unwrap();
        cache.update(&e);
        assert!(cache.groups == scene_instances(&e));
        e.execute(Command::Redo).unwrap();
        cache.update(&e);
        assert!(cache.groups == scene_instances(&e));
        // Independent renderers consume the same retained history, never drain it.
        let mut second = IncrementalInstances::default();
        second.update(&e);
        let mut object = e.document.objects[7000].clone();
        object.position[1] = 2.;
        e.execute(Command::Update { object }).unwrap();
        assert_eq!(cache.update(&e).visited, 1);
        assert_eq!(second.update(&e).visited, 1);
        assert!(cache.groups == second.groups);
    }
    #[test]
    fn structural_changes_history_gaps_and_replacements_rebuild_safely() {
        use crate::editor::Command;
        let mut e = Editor::new();
        let mut cache = IncrementalInstances::default();
        cache.update(&e);
        for command in [
            Command::Add {
                kind: "sphere".into(),
            },
            Command::Delete,
            Command::Undo,
            Command::Redo,
        ] {
            e.execute(command).unwrap();
            assert!(!cache.update(&e).full);
            assert!(cache.groups == scene_instances(&e));
        }
        for flag in 0..3 {
            let mut object = e.document.objects[0].clone();
            match flag {
                0 => object.visible = false,
                1 => object.visible = true,
                _ => object.mirror = true,
            };
            e.execute(Command::Update { object }).unwrap();
            assert!(!cache.update(&e).full);
            assert!(cache.groups == scene_instances(&e));
        }
        let mut object = e.document.objects[0].clone();
        object.kind = "plane".into();
        e.execute(Command::Update { object }).unwrap();
        assert!(!cache.update(&e).full);
        for step in 1..=140 {
            let mut object = e.document.objects[0].clone();
            object.position[0] = step as f32;
            e.execute(Command::Update { object }).unwrap();
        }
        assert_eq!(e.render_changes.len(), 128);
        assert!(cache.update(&e).full);
        assert!(cache.groups == scene_instances(&e));
        e.document = crate::document::Document::default();
        e.invalidate_document();
        assert!(cache.update(&e).full);
        assert!(cache.groups == scene_instances(&e));
    }

    #[test]
    fn mixed_structural_edits_match_full_build_and_replay_gpu_ranges() {
        use crate::editor::Command;
        let mut e = Editor::new();
        let mut cache = IncrementalInstances::default();
        cache.update(&e);
        let mut shadow = cache.groups.clone();
        let mut seed = 42_u64;
        for step in 0..600 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let choice = (seed >> 32) as usize;
            let index = choice % e.document.objects.len().max(1);
            if e.document.objects.is_empty() || choice.is_multiple_of(8) {
                e.execute(Command::Add {
                    kind: ["cube", "sphere", "plane"][choice % 3].into(),
                })
                .unwrap();
            } else {
                let mut object = e.document.objects[index].clone();
                match choice % 8 {
                    1 => {
                        object.kind = ["cube", "sphere", "plane"][(choice / 8) % 3].into();
                        e.execute(Command::Update { object }).unwrap();
                    }
                    2 => {
                        object.visible = !object.evaluated_visibility();
                        e.execute(Command::Update { object }).unwrap();
                    }
                    3 => {
                        object.mirror = !object.evaluated_mirror();
                        e.execute(Command::Update { object }).unwrap();
                    }
                    4 => {
                        e.execute(Command::Select { id: object.id }).unwrap();
                        e.execute(Command::Delete).unwrap();
                    }
                    5 => e.execute(Command::Undo).unwrap(),
                    6 => e.execute(Command::Redo).unwrap(),
                    _ => {
                        object.position = [step as f32, 1., 2.];
                        e.execute(Command::Update { object }).unwrap();
                    }
                }
            }
            // Accumulate several changes between render calls, including delete/re-add.
            if step % 7 != 0 {
                continue;
            }
            let update = cache.update(&e);
            assert!(!update.full);
            assert!(cache.groups == scene_instances(&e), "oracle step {step}");
            for (batch, values) in shadow.iter_mut().enumerate() {
                values.resize(cache.groups[batch].len(), bytemuck::Zeroable::zeroed());
                for range in &update.ranges[batch] {
                    values[range.clone()].copy_from_slice(&cache.groups[batch][range.clone()]);
                }
            }
            assert!(shadow == cache.groups, "range replay step {step}");
            e.document.validate().unwrap();
        }
        // Arbitrary same-length reorder via the core splice API also preserves batch order.
        let mut reversed = e.document.objects.clone();
        reversed.reverse();
        e.edit_span(0, reversed.len(), reversed, e.document.selected)
            .unwrap();
        cache.update(&e);
        assert!(cache.groups == scene_instances(&e));
    }
    #[test]
    fn structural_change_touches_only_source_and_destination_batches() {
        use crate::editor::Command;
        let mut e = Editor::new();
        for id in 2..=10_000 {
            let mut object = e.document.objects[0].clone();
            object.id = id;
            e.document.objects.push(object);
        }
        e.invalidate_document();
        e.select(None);
        let mut cache = IncrementalInstances::default();
        cache.update(&e);
        let mut object = e.document.objects[5000].clone();
        object.kind = "sphere".into();
        e.execute(Command::Update { object }).unwrap();
        let update = cache.update(&e);
        assert!(!update.full);
        assert_eq!(update.visited, 1);
        assert_eq!(update.ranges[0], vec![5000..9999]);
        assert_eq!(update.ranges[1], vec![0..1]);
        assert!(update.ranges[2].is_empty());
        assert!(cache.groups == scene_instances(&e));
        e.execute(Command::Undo).unwrap();
        cache.update(&e);
        assert!(cache.groups == scene_instances(&e));
    }

    #[test]
    fn snap_markers_render_even_when_the_moving_pivot_is_outside_the_view() {
        let mut e = Editor::new();
        e.tool = crate::gizmo::Tool::Move;
        let h = crate::gizmo::handles(&e, [800., 600.]).unwrap();
        let mut drag =
            crate::gizmo::TransformDrag::begin(&e, "markers".into(), h.origin, [800., 600.], true)
                .unwrap();
        drag.vertex_markers = Some(([300., 200.], Some([400., 300.])));
        e.transform_drag = Some(drag);
        e.document.objects[0].position = [1000., 0., 0.];
        assert!(crate::gizmo::handles(&e, [800., 600.]).is_none());
        assert_eq!(gizmo_geometry(&e, [800., 600.]).len(), 48);
    }
    #[test]
    #[ignore = "Requires Metal and U3D_USD_FIXTURE downloaded from SimReady"]
    fn gpu_real_simready_mesh() {
        pollster::block_on(async {
            let adapter = wgpu::Instance::default()
                .request_adapter(&Default::default())
                .await
                .unwrap();
            let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
            device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut scene = GpuScene::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            let mut e = Editor::new();
            e.document.objects.clear();
            e.invalidate_document();
            let imported = crate::usd::tests::real_fixture();
            let expected = imported.report.triangles;
            e.import_usd(imported).unwrap();
            e.select(None);
            scene.update(&device, &queue, &e, 1.);
            assert_eq!(
                scene
                    .meshes
                    .values()
                    .map(|(_, b)| b.vertex_count as usize / 3)
                    .sum::<usize>(),
                expected
            );
            assert!(scene.instance_cache.groups.iter().all(|g| g.is_empty()));
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("SimReady preview"),
                size: wgpu::Extent3d {
                    width: 512,
                    height: 512,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 512 * 512 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            scene.encode(
                &mut encoder,
                &target.create_view(&Default::default()),
                &depth_view(&device, 512, 512),
                &[(ViewKind::Perspective, [0, 0, 512, 512])],
            );
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(512 * 4),
                        rows_per_image: Some(512),
                    },
                },
                wgpu::Extent3d {
                    width: 512,
                    height: 512,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| tx.send(result).unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            rx.recv().unwrap().unwrap();
            let pixels = readback.slice(..).get_mapped_range();
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[0] > 100 && p[1] > 100 && p[2] > 100)
                    .count()
                    > 100
            );
            if let Ok(path) = std::env::var("U3D_USD_RENDER") {
                let mut image = b"P6\n512 512\n255\n".to_vec();
                for rgba in pixels.as_chunks::<4>().0 {
                    image.extend_from_slice(&rgba[..3]);
                }
                std::fs::write(path, image).unwrap();
            }
            drop(pixels);
            readback.unmap();
            assert!(device.pop_error_scope().await.is_none());
        });
    }
    #[test]
    #[ignore = "Requires a GPU adapter; run explicitly on a GPU-enabled host"]
    fn gpu_offscreen_instanced_scene() {
        pollster::block_on(async {
            let adapter = wgpu::Instance::default()
                .request_adapter(&Default::default())
                .await
                .expect("GPU adapter unavailable");
            let (device, queue) = adapter.request_device(&Default::default()).await.unwrap();
            device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut scene = GpuScene::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            let base = scene_instances(&Editor::new())[0][0];
            let mut values = vec![base; 2];
            let mut buffer = VertexBuffer::new(&device, 256);
            assert_eq!(buffer.upload(&device, &queue, &values), 160);
            assert_eq!(buffer.upload(&device, &queue, &values), 0);
            values[1].model[3][0] = 3.;
            assert_eq!(buffer.upload(&device, &queue, &values), 80);
            values.push(base); // Within the retained allocation.
            assert_eq!(buffer.upload(&device, &queue, &values), 80);
            values.push(base); // Expansion must initialize even unchanged slots.
            assert_eq!(buffer.upload(&device, &queue, &values), 320);
            assert_eq!(buffer.upload(&device, &queue, &values[..1]), 0);
            assert_eq!(buffer.upload(&device, &queue, &values), 240);
            assert_eq!(buffer.upload(&device, &queue, &[]), 0);
            assert_eq!(buffer.upload(&device, &queue, &values), 320);
            // Read back actual GPU contents: validate offsets and retained unchanged slots.
            values[2].color[1] = 0.25;
            assert_eq!(buffer.upload(&device, &queue, &values), 80);
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Instance delta verification"),
                size: 320,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&buffer.buffer, 0, &readback, 0, 320);
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            readback
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    tx.send(result).unwrap();
                });
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            rx.recv().unwrap().unwrap();
            {
                let actual = readback.slice(..).get_mapped_range();
                assert_eq!(&*actual, bytemuck::cast_slice::<Instance, u8>(&values));
            }
            readback.unmap();
            // Exercise growth, multiple kinds, mirror, resize, and empty-after-populated.
            let mut e = Editor::new();
            for id in 2..20 {
                let mut o = e.document.objects[0].clone();
                o.id = id;
                o.kind = ["cube", "sphere", "plane"][(id % 3) as usize].into();
                o.rotation = [31., -47., 73.];
                o.scale = [-1., 0.5, 2.];
                o.shear = [0.3, -0.4, 0.2];
                o.mirror = true;
                e.document.objects.push(o);
            }
            e.invalidate_document();
            e.import_usd(crate::usd::tests::fixture()).unwrap();
            let imported_id = e.document.selected.unwrap();
            scene.update(&device, &queue, &e, 1.);
            assert_eq!(scene.meshes.len(), 1);
            assert_eq!(scene.meshes[&imported_id].1.vertex_count, 9);
            e.execute(crate::editor::Command::Undo).unwrap();
            scene.update(&device, &queue, &e, 1.);
            assert!(scene.meshes.is_empty());
            e.execute(crate::editor::Command::Redo).unwrap();
            scene.update(&device, &queue, &e, 1.);
            assert_eq!(scene.meshes.len(), 1);
            for size in [64, 128] {
                let target = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: size,
                        height: size,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                let depth = depth_view(&device, size, size);
                scene.update(&device, &queue, &e, 1.);
                let mut object = e.document.objects[0].clone();
                object.position[0] += 0.1;
                e.execute(crate::editor::Command::Update { object })
                    .unwrap();
                scene.update(&device, &queue, &e, 1.);
                for tool in [
                    crate::gizmo::Tool::Move,
                    crate::gizmo::Tool::Rotate,
                    crate::gizmo::Tool::Scale,
                ] {
                    e.tool = tool;
                    if tool == crate::gizmo::Tool::Move {
                        let h = crate::gizmo::handles(&e, [size as f32; 2]).unwrap();
                        let mut drag = crate::gizmo::TransformDrag::begin(
                            &e,
                            "gpu-vertex".into(),
                            h.origin,
                            [size as f32; 2],
                            true,
                        )
                        .unwrap();
                        drag.vertex_markers =
                            Some(([size as f32 * 0.4; 2], Some([size as f32 * 0.6; 2])));
                        e.transform_drag = Some(drag);
                    }
                    scene.views[0].update_gizmo(&queue, &e, [size as f32; 2]);
                    assert!(scene.views[0].gizmo_count >= 6 && scene.views[0].gizmo_count <= 2048);
                    let mut encoder = device.create_command_encoder(&Default::default());
                    scene.encode(
                        &mut encoder,
                        &target.create_view(&Default::default()),
                        &depth,
                        &[(ViewKind::Perspective, [0, 0, size, size])],
                    );
                    queue.submit([encoder.finish()]);
                    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                    e.transform_drag = None;
                }
            }
            let layout = ViewLayout {
                four: true,
                views: [
                    ViewKind::Top,
                    ViewKind::Perspective,
                    ViewKind::Front,
                    ViewKind::Side,
                ],
                split: [0.38, 0.61],
            };
            let panes: Vec<_> = layout.panes(257, 259).collect();
            for (slot, (view, [_, _, width, height])) in panes.iter().copied().enumerate() {
                scene.views[slot].upload_camera(
                    &queue,
                    Projection::for_view(&e, view).matrix(width as f32 / height as f32),
                );
                scene.views[slot].gizmo_count = 0;
            }
            let quad = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Four viewport smoke test"),
                size: wgpu::Extent3d {
                    width: 257,
                    height: 259,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            scene.encode(
                &mut encoder,
                &quad.create_view(&Default::default()),
                &depth_view(&device, 257, 259),
                &panes,
            );
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            for step in 0..18 {
                let mut object = e.document.objects[step % e.document.objects.len()].clone();
                object.mirror = !object.evaluated_mirror();
                object.visible = step % 4 != 0;
                object.kind = ["cube", "sphere", "plane"][step % 3].into();
                e.execute(crate::editor::Command::Update { object })
                    .unwrap();
                scene.update(&device, &queue, &e, 1.);
                assert!(scene.instance_cache.groups == scene_instances(&e));
            }
            e.execute(crate::editor::Command::Add {
                kind: "cube".into(),
            })
            .unwrap();
            scene.update(&device, &queue, &e, 1.);
            e.execute(crate::editor::Command::Delete).unwrap();
            scene.update(&device, &queue, &e, 1.);
            e.execute(crate::editor::Command::Undo).unwrap();
            scene.update(&device, &queue, &e, 1.);
            for batch in 0..3 {
                if scene.instance_cache.groups[batch].is_empty() {
                    continue;
                }
                let expected =
                    bytemuck::cast_slice::<Instance, u8>(&scene.instance_cache.groups[batch]);
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: expected.len() as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                encoder.copy_buffer_to_buffer(
                    &scene.batches[batch].instances.buffer,
                    0,
                    &readback,
                    0,
                    expected.len() as u64,
                );
                queue.submit([encoder.finish()]);
                let (tx, rx) = std::sync::mpsc::channel();
                readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                rx.recv().unwrap().unwrap();
                assert_eq!(&*readback.slice(..).get_mapped_range(), expected);
                readback.unmap();
            }
            e.document.objects.clear();
            e.invalidate_document();
            scene.update(&device, &queue, &e, 1.);
            assert!(scene.batches.iter().all(|b| b.instance_count == 0));
            assert!(device.pop_error_scope().await.is_none());
        });
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;
    #[test]
    fn picking_follows_pan_projection_visibility_and_mirrored_geometry() {
        let mut e = Editor::new();
        e.yaw = 0.;
        e.pitch = 0.;
        assert_eq!(pick(&e, 0., 0., 1.).unwrap(), Some(1));
        assert_eq!(pick(&e, 0.99, 0.99, 1.).unwrap(), None);
        let mut object = e.document.objects[0].clone();
        object.position = [2., 0., 0.];
        object.mirror = true;
        e.execute(crate::editor::Command::Update {
            object: object.clone(),
        })
        .unwrap();
        e.camera_target = [-2., 0., 0.];
        assert_eq!(pick(&e, 0., 0., 1.).unwrap(), Some(1));
        object.visible = false;
        e.execute(crate::editor::Command::Update { object })
            .unwrap();
        assert_eq!(pick(&e, 0., 0., 1.).unwrap(), None);
        assert!(pick(&e, f32::NAN, 0., 1.).is_err());
    }
    #[test]
    fn picking_chooses_nearest_surface_and_handles_negative_scale() {
        let mut e = Editor::new();
        e.yaw = 0.;
        e.pitch = 0.;
        let mut object = e.document.objects[0].clone();
        object.id = 2;
        object.position[2] = 2.;
        object.scale = [-1., 2., 1.];
        let mut doc = e.document.clone();
        doc.objects.push(object);
        e.commit(doc).unwrap();
        assert_eq!(pick(&e, 0., 0., 1.).unwrap(), Some(2));
    }
    #[test]
    fn imported_mesh_picking_focus_and_no_primitive_placeholder() {
        let mut e = Editor::new();
        e.import_usd(crate::usd::tests::fixture()).unwrap();
        let id = e.document.selected.unwrap();
        e.document.objects[0].visible = false;
        e.invalidate_document();
        e.yaw = 0.;
        e.pitch = 0.;
        e.camera_target = [0.3, 1.5, 0.];
        e.distance = 4.;
        assert_eq!(pick(&e, 0., 0., 1.).unwrap(), Some(id));
        frame_selection(&mut e, 0.5).unwrap();
        assert_eq!(e.camera_target, [1., 1., 0.]);
        assert!(scene_instances(&e).iter().all(|g| g.is_empty()));
    }
    #[test]
    fn frame_selection_fits_rotated_mirrored_bounds_at_narrow_aspect() {
        let mut e = Editor::new();
        let mut object = e.document.objects[0].clone();
        object.position = [5., 2., 3.];
        object.rotation = [25., 40., 10.];
        object.scale = [2., 3., 1.];
        object.shear = [1.2, -0.7, 0.3];
        object.mirror = true;
        e.execute(crate::editor::Command::Update {
            object: object.clone(),
        })
        .unwrap();
        let history = e.undo.len();
        frame_selection(&mut e, 0.5).unwrap();
        assert_eq!(e.camera_target[0], 0.);
        let matrix = camera_matrix(&e, 0.5);
        for mirrored in [false, true] {
            for point in object_geometry(&e, &object).iter().flatten() {
                let world = world_point(model_matrix(&object, mirrored), *point);
                let clip: [f32; 4] = std::array::from_fn(|i| {
                    matrix[3][i] + (0..3).map(|j| matrix[j][i] * world[j]).sum::<f32>()
                });
                assert!(
                    clip[3] > 0.
                        && (clip[0] / clip[3]).abs() < 1.
                        && (clip[1] / clip[3]).abs() < 1.
                );
            }
        }
        assert_eq!(history, e.undo.len());
    }
    #[test]
    fn shear_only_edits_invalidate_instances_and_remain_pickable_outside_old_bounds() {
        let mut e = Editor::new();
        e.yaw = 0.;
        e.pitch = 0.;
        e.distance = 30.;
        let mut cache = InstanceCache::default();
        let (original, _) = cache.build(&e);
        let mut object = e.document.objects[0].clone();
        object.shear = [20., 0., 0.];
        e.execute(crate::editor::Command::Update { object })
            .unwrap();
        let (changed, rebuilt) = cache.build(&e);
        assert_eq!(rebuilt, 1);
        assert!(changed != original);
        // Ray through [8,.4,0], well outside the old unsheared bounding sphere.
        assert_eq!(
            pick(&e, 8. * 1.8 / 30., 0.4 * 1.8 / 30., 1.).unwrap(),
            Some(1)
        );
        e.execute(crate::editor::Command::Undo).unwrap();
        let (restored, rebuilt) = cache.build(&e);
        assert_eq!(rebuilt, 1);
        assert!(restored == original);
    }
}
