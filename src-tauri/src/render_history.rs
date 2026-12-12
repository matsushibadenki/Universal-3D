//! Session-local, bounded GPU snapshots for side-by-side Render View.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use wgpu::util::DeviceExt;

const MAX_ENTRIES: usize = 4;
const MAX_BYTES: u64 = 48 * 1024 * 1024;

#[repr(u32)]
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Raw,
    Denoised,
    Mixed,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Selection {
    pub id: u32,
    pub variant: Variant,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Get,
    Capture,
    Show { left: Selection, right: Selection },
    Live,
    Remove { id: u32 },
}

#[derive(Clone, Serialize)]
pub struct EntryInfo {
    pub id: u32,
    pub size: [u32; 2],
    pub samples: u32,
    pub gains: [f32; 4],
}

#[derive(Default, Serialize)]
pub struct Status {
    pub entries: Vec<EntryInfo>,
    pub comparison: Option<[Selection; 2]>,
    pub bytes: u64,
}

pub struct Source<'a> {
    pub raw: &'a wgpu::Buffer,
    pub denoised: &'a wgpu::Buffer,
    pub aovs: &'a wgpu::Buffer,
    pub size: [u32; 2],
    pub samples: u32,
    pub gains: [f32; 4],
}

struct Entry {
    info: EntryInfo,
    bytes: u64,
    views: [wgpu::BindGroup; 3],
}

pub struct History {
    capture: wgpu::ComputePipeline,
    view: wgpu::RenderPipeline,
    entries: VecDeque<Entry>,
    comparison: Option<[Selection; 2]>,
    sequence: u32,
}

impl History {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Result<Self, String> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = |source: &'static str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Render View"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let capture_shader = shader(include_str!("render_history.wgsl"));
        let capture = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Render View capture"),
            layout: None,
            module: &capture_shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let view_shader = shader(include_str!("render_history_view.wgsl"));
        let view = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Render View presentation"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &view_shader,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &view_shader,
                entry_point: Some("fragment_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            return Err(error.to_string());
        }
        Ok(Self {
            capture,
            view,
            entries: VecDeque::new(),
            comparison: None,
            sequence: 0,
        })
    }

    pub fn status(&self) -> Status {
        Status {
            entries: self
                .entries
                .iter()
                .rev()
                .map(|entry| entry.info.clone())
                .collect(),
            comparison: self.comparison,
            bytes: self.entries.iter().map(|entry| entry.bytes).sum(),
        }
    }

    pub fn comparing(&self) -> bool {
        self.comparison.is_some()
    }

    pub fn show(&mut self, selection: [Selection; 2]) -> Result<(), String> {
        if selection
            .iter()
            .any(|slot| !self.entries.iter().any(|entry| entry.info.id == slot.id))
        {
            return Err(
                "Render View snapshot is unavailable / 履歴が見つかりません / 找不到渲染历史"
                    .into(),
            );
        }
        self.comparison = Some(selection);
        Ok(())
    }

    pub fn live(&mut self) {
        self.comparison = None;
    }

    pub fn remove(&mut self, id: u32) {
        self.entries.retain(|entry| entry.info.id != id);
        if self
            .comparison
            .is_some_and(|slots| slots.iter().any(|slot| slot.id == id))
        {
            self.live();
        }
    }

    pub fn record(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: Source<'_>,
    ) -> Result<(), String> {
        let bytes = u64::from(source.size[0]) * u64::from(source.size[1]) * 48;
        if bytes > MAX_BYTES {
            return Err("Render View snapshot exceeds budget".into());
        }
        let id = self
            .sequence
            .checked_add(1)
            .ok_or("Render View identifier limit")?;
        while self.entries.len() >= MAX_ENTRIES
            || self.entries.iter().map(|entry| entry.bytes).sum::<u64>() + bytes > MAX_BYTES
        {
            let oldest = self
                .entries
                .front()
                .expect("nonempty over-budget history")
                .info
                .id;
            self.remove(oldest);
        }

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Render View RGB snapshots"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let [width, height] = source.size;
        let params: [u32; 8] = [
            width,
            height,
            0,
            0,
            source.gains[0].to_bits(),
            source.gains[1].to_bits(),
            source.gains[2].to_bits(),
            source.gains[3].to_bits(),
        ];
        let uniform = uniform(device, &params);
        let bind = |layout: wgpu::BindGroupLayout, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers
                .iter()
                .enumerate()
                .map(|(index, buffer)| wgpu::BindGroupEntry {
                    binding: index as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Render View bindings"),
                layout: &layout,
                entries: &entries,
            })
        };
        let capture = bind(
            self.capture.get_bind_group_layout(0),
            &[source.raw, source.denoised, source.aovs, &uniform, &buffer],
        );
        let views = std::array::from_fn(|variant| {
            let info = self::uniform(device, &[width, height, variant as u32, 0]);
            bind(self.view.get_bind_group_layout(0), &[&buffer, &info])
        });
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.capture);
            pass.set_bind_group(0, &capture, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        self.entries.push_back(Entry {
            info: EntryInfo {
                id,
                size: source.size,
                samples: source.samples,
                gains: source.gains,
            },
            bytes,
            views,
        });
        self.sequence = id;
        Ok(())
    }

    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        surface: &wgpu::TextureView,
        size: [u32; 2],
    ) {
        let Some(slots) = self.comparison else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Render View A/B"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: surface,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.view);
        let half = size[0] as f32 * 0.5;
        let height = size[1] as f32;
        for (index, selection) in slots.into_iter().enumerate() {
            if let Some(entry) = self
                .entries
                .iter()
                .find(|entry| entry.info.id == selection.id)
            {
                let [w, h] = entry.info.size.map(|v| v as f32);
                let scale = (half / w).min(height / h);
                let width = (w * scale).min(half);
                let h = (h * scale).min(height);
                pass.set_viewport(
                    half * index as f32 + (half - width) * 0.5,
                    (height - h) * 0.5,
                    width,
                    h,
                    0.,
                    1.,
                );
                pass.set_bind_group(0, &entry.views[selection.variant as usize], &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }
}

fn uniform(device: &wgpu::Device, contents: &[u32]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Render View parameters"),
        contents: bytemuck::cast_slice(contents),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}
