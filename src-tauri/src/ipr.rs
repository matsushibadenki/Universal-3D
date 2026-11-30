//! Native viewport progressive renderer. The film remains on the surface device.
use crate::document::Editor;
use crate::render_scene::{GpuParams, RenderCamera, RenderScene};
use serde::Serialize;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[derive(Serialize, Default)]
pub struct Status {
    pub active: bool,
    pub denoise: bool,
    pub samples: u32,
    pub total: u32,
    pub error: Option<String>,
}

pub struct Ipr {
    compute: wgpu::ComputePipeline,
    present: wgpu::RenderPipeline,
    denoiser: wgpu::ComputePipeline,
    denoise: bool,
    film: Option<Film>,
    previous: Option<RenderScene>,
    camera: Option<RenderCamera>,
    revisions: Option<(u64, u64, u64)>,
}

struct Film {
    identity: Arc<()>,
    buffer: wgpu::Buffer,
    params: GpuParams,
    uniform: wgpu::Buffer,
    compute: wgpu::BindGroup,
    present: wgpu::BindGroup,
    filtered: crate::denoise::FilteredFilm,
    present_filtered: wgpu::BindGroup,
    filtered_samples: u32,
    displayed_denoise: bool,
    size: [u32; 2],
    samples: u32,
    presented: u32,
    total: u32,
}

pub const STALE_EXPORT: &str =
    "IPR changed during export. Render again before saving / 書き出し中にIPRが変わりました。再描画後に保存してください / 导出期间 IPR 已改变，请重新渲染后保存";

pub struct ExportFence {
    film: Arc<()>,
    revisions: (u64, u64, u64),
    camera: Option<RenderCamera>,
}

pub struct Readback {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    size: [u32; 2],
    samples: u32,
    pub fence: ExportFence,
}

#[derive(Serialize)]
pub struct Exported {
    pub width: u32,
    pub height: u32,
    pub samples: u32,
    pub min_pixel_samples: u32,
    pub max_pixel_samples: u32,
}

impl Readback {
    pub fn resolve(self) -> Result<(ExportFence, Exported, Vec<image::Rgb<f32>>), String> {
        let slice = self.buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(self.submission),
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .map_err(message)?;
        rx.recv_timeout(std::time::Duration::from_secs(1))
            .map_err(message)?
            .map_err(message)?;
        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((self.size[0] * self.size[1]) as usize);
        let mut minimum = self.samples;
        let mut maximum = 0;
        for bytes in mapped.chunks_exact(16) {
            let rgba: [f32; 4] = std::array::from_fn(|channel| {
                f32::from_ne_bytes(
                    bytes[channel * 4..channel * 4 + 4]
                        .try_into()
                        .expect("four bytes"),
                )
            });
            if !(1. ..=self.samples as f32).contains(&rgba[3]) || rgba[3].fract() != 0. {
                return Err("Unexpected IPR sample count / IPRのサンプル数が一致しません / IPR 采样数不匹配".into());
            }
            minimum = minimum.min(rgba[3] as u32);
            maximum = maximum.max(rgba[3] as u32);
            let rgb = [rgba[0], rgba[1], rgba[2]].map(|sum| sum / rgba[3]);
            if rgb.iter().any(|value| !(0. ..=1e37).contains(value)) {
                return Err("IPR color cannot be encoded as RGBE / IPRの色をRGBEで保存できません / IPR 颜色无法编码为 RGBE".into());
            }
            pixels.push(image::Rgb(rgb));
        }
        drop(mapped);
        self.buffer.unmap();
        Ok((
            self.fence,
            Exported {
                width: self.size[0],
                height: self.size[1],
                samples: self.samples,
                min_pixel_samples: minimum,
                max_pixel_samples: maximum,
            },
            pixels,
        ))
    }
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn revisions(editor: &Editor) -> (u64, u64, u64) {
    (
        editor.document_epoch,
        editor.content_revision,
        editor.render_revision,
    )
}

impl Ipr {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Result<Self, String> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = |source: &'static str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Viewport IPR"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let compute_shader = shader(include_str!("render_reference.wgsl"));
        let compute = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("IPR sample"),
            layout: None,
            module: &compute_shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let display = shader(include_str!("ipr.wgsl"));
        let present = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("IPR presentation"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &display,
                entry_point: Some("vertex_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &display,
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
        let denoiser = crate::denoise::pipeline(device);
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            return Err(error.to_string());
        }
        Ok(Self {
            compute,
            present,
            denoiser,
            denoise: false,
            film: None,
            previous: None,
            camera: None,
            revisions: None,
        })
    }

    pub fn status(&self) -> Status {
        let (samples, total) = self
            .film
            .as_ref()
            .map_or((0, 0), |film| (film.presented, film.total));
        Status {
            active: true,
            denoise: self.denoise,
            samples,
            total,
            error: None,
        }
    }

    pub fn set_denoise(&mut self, enabled: bool) {
        self.denoise = enabled;
    }

    pub fn needs_tick(&self, editor: &Editor) -> bool {
        self.film.as_ref().is_none_or(|film| {
            film.presented < film.total || film.displayed_denoise != self.denoise
        }) || self.revisions
            != Some((
                editor.document_epoch,
                editor.content_revision,
                editor.render_revision,
            ))
            || self.camera != RenderScene::ipr_camera(editor)
    }

    pub fn sync(&mut self, device: &wgpu::Device, editor: &Editor) -> Result<(), String> {
        let revisions = (
            editor.document_epoch,
            editor.content_revision,
            editor.render_revision,
        );
        let camera = RenderScene::ipr_camera(editor);
        if self.revisions == Some(revisions) && self.camera == camera {
            return Ok(());
        }
        let scene = RenderScene::capture(editor);
        if self.camera != camera
            || self
                .previous
                .as_ref()
                .is_none_or(|previous| !scene.changes_from(previous).is_empty())
        {
            let (acceleration, params, size) = scene.gpu_inputs(camera.as_ref(), Some(512))?;
            self.film = Some(Film::new(
                device,
                self,
                acceleration,
                params,
                size,
                scene.sample_limit().min(1024),
                scene.environment_pixels(),
            )?);
        }
        self.revisions = Some(revisions);
        self.camera = camera;
        self.previous = Some(scene);
        Ok(())
    }

    pub fn begin_export(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        editor: &Editor,
    ) -> Result<Readback, String> {
        let revision = revisions(editor);
        let camera = RenderScene::ipr_camera(editor);
        if self.revisions != Some(revision) || self.camera != camera {
            return Err(STALE_EXPORT.into());
        }
        let film = self.film.as_ref().filter(|film| film.presented > 0).ok_or(
            "Wait for an IPR sample / IPRサンプルの完了を待ってください / 请等待 IPR 采样完成",
        )?;
        let size = film.buffer.size();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR HDR readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        // Queue ordering includes any sample already submitted, and excludes subsequent samples.
        encoder.copy_buffer_to_buffer(&film.buffer, 0, &buffer, 0, size);
        let submission = queue.submit([encoder.finish()]);
        Ok(Readback {
            device: device.clone(),
            buffer,
            submission,
            size: film.size,
            samples: film.samples,
            fence: ExportFence {
                film: film.identity.clone(),
                revisions: revision,
                camera,
            },
        })
    }

    pub fn export_is_current(&self, editor: &Editor, fence: &ExportFence) -> bool {
        revisions(editor) == fence.revisions
            && RenderScene::ipr_camera(editor) == fence.camera
            && self
                .film
                .as_ref()
                .is_some_and(|film| Arc::ptr_eq(&film.identity, &fence.film))
    }

    pub fn encode_sample(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) -> bool {
        let Some(film) = &mut self.film else {
            return false;
        };
        if film.samples >= film.total {
            return false;
        }
        crate::render_reference::configure_sample(&mut film.params, film.samples);
        queue.write_buffer(&film.uniform, 0, bytemuck::cast_slice(&film.params));
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.compute);
            pass.set_bind_group(0, &film.compute, &[]);
            pass.dispatch_workgroups(film.size[0].div_ceil(8), film.size[1].div_ceil(8), 1);
        }
        film.samples += 1;
        true
    }

    pub fn encode_display(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        target_size: [u32; 2],
    ) {
        let Some(film) = &mut self.film else {
            return;
        };
        film.presented = film.samples;
        film.displayed_denoise = self.denoise;
        if self.denoise && film.samples > 0 && film.filtered_samples != film.samples {
            film.filtered.encode(encoder, &self.denoiser, film.size);
            film.filtered_samples = film.samples;
        }
        let scale = (target_size[0] as f32 / film.size[0] as f32)
            .min(target_size[1] as f32 / film.size[1] as f32);
        let width = film.size[0] as f32 * scale;
        let height = film.size[1] as f32 * scale;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Viewport IPR presentation"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if film.samples == 0 {
            return;
        }
        pass.set_viewport(
            ((target_size[0] as f32 - width) * 0.5).max(0.),
            ((target_size[1] as f32 - height) * 0.5).max(0.),
            width.min(target_size[0] as f32),
            height.min(target_size[1] as f32),
            0.,
            1.,
        );
        pass.set_pipeline(&self.present);
        let image = if self.denoise {
            &film.present_filtered
        } else {
            &film.present
        };
        pass.set_bind_group(0, image, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Film {
    fn new(
        device: &wgpu::Device,
        pipeline: &Ipr,
        acceleration: crate::render_bvh::Acceleration,
        mut params: GpuParams,
        size: [u32; 2],
        total: u32,
        environment: &[[f32; 4]],
    ) -> Result<Self, String> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let upload = |label, contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let faces = upload(
            "IPR triangles",
            bytemuck::cast_slice(&acceleration.triangles),
            storage,
        );
        let nodes = upload(
            "IPR BVH",
            bytemuck::cast_slice(&acceleration.nodes),
            storage,
        );
        let instances = upload(
            "IPR instances",
            bytemuck::cast_slice(&acceleration.instances),
            storage,
        );
        params[75][2] = 1.;
        let uniform = upload(
            "IPR parameters",
            bytemuck::cast_slice(&params),
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let film = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR linear film"),
            size: u64::from(size[0]) * u64::from(size[1]) * 16,
            usage: storage | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let stats = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR variance"),
            size: if params[75][1] > 0. { film.size() } else { 16 },
            usage: storage,
            mapped_at_creation: false,
        });
        let guides = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR normal and depth"),
            size: film.size(),
            usage: storage,
            mapped_at_creation: false,
        });
        let environment = upload("IPR HDR", bytemuck::cast_slice(environment), storage);
        let bind = |layout: wgpu::BindGroupLayout, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers
                .iter()
                .enumerate()
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding: binding as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Viewport IPR bindings"),
                layout: &layout,
                entries: &entries,
            })
        };
        let compute = bind(
            pipeline.compute.get_bind_group_layout(0),
            &[
                &faces,
                &uniform,
                &film,
                &nodes,
                &instances,
                &environment,
                &stats,
                &guides,
            ],
        );
        let present = bind(
            pipeline.present.get_bind_group_layout(0),
            &[&film, &uniform],
        );
        let filtered =
            crate::denoise::FilteredFilm::new(device, &pipeline.denoiser, &film, &guides, &uniform);
        let present_filtered = bind(
            pipeline.present.get_bind_group_layout(0),
            &[&filtered.output, &uniform],
        );
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            return Err(error.to_string());
        }
        Ok(Self {
            identity: Arc::new(()),
            buffer: film,
            params,
            uniform,
            compute,
            present,
            filtered,
            present_filtered,
            filtered_samples: 0,
            displayed_denoise: false,
            size,
            samples: 0,
            presented: 0,
            total,
        })
    }
}
