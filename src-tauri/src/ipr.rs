//! Native viewport progressive renderer. The film remains on the surface device.
use crate::document::Editor;
use crate::render_scene::{GpuParams, RenderCamera, RenderScene};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(u32)]
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Beauty = 0,
    Albedo = 1,
    Normal = 2,
    Depth = 3,
    Samples = 4,
    Variance = 5,
    Composite = 6,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Display {
    pub view: View,
    pub gains: [f32; 4],
}

impl Default for Display {
    fn default() -> Self {
        Self {
            view: View::Beauty,
            gains: [1.; 4],
        }
    }
}

#[derive(Serialize, Default)]
pub struct Status {
    pub active: bool,
    pub denoise: bool,
    pub display: Display,
    pub samples: u32,
    pub total: u32,
    pub size: Option<[u32; 2]>,
    pub region: Option<[f32; 4]>,
    pub error: Option<String>,
}

pub struct Ipr {
    compute: wgpu::ComputePipeline,
    present: wgpu::RenderPipeline,
    denoiser: wgpu::ComputePipeline,
    denoise: bool,
    display: Display,
    film: Option<Film>,
    previous: Option<RenderScene>,
    camera: Option<RenderCamera>,
    revisions: Option<(u64, u64, u64)>,
    region: Option<[f32; 4]>,
}

struct Film {
    identity: Arc<()>,
    buffer: wgpu::Buffer,
    params: GpuParams,
    uniform: wgpu::Buffer,
    compute: wgpu::BindGroup,
    present: wgpu::BindGroup,
    filtered: crate::denoise::FilteredFilm,
    aovs: wgpu::Buffer,
    present_filtered: wgpu::BindGroup,
    filtered_samples: u32,
    displayed_denoise: bool,
    displayed: Option<Display>,
    display_uniform: wgpu::Buffer,
    size: [u32; 2],
    region: [u32; 4],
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
        let [width, height] = self.size;
        let mut pixels = Vec::with_capacity((width * height) as usize);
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
                width,
                height,
                samples: self.samples,
                min_pixel_samples: minimum,
                max_pixel_samples: maximum,
            },
            pixels,
        ))
    }
}

fn pixel_region(region: Option<[f32; 4]>, [width, height]: [u32; 2]) -> [u32; 4] {
    let Some([x0, y0, x1, y1]) = region else {
        return [0, 0, width, height];
    };
    let left = ((x0 * width as f32).floor() as u32).min(width - 1);
    let top = ((y0 * height as f32).floor() as u32).min(height - 1);
    let right = ((x1 * width as f32).ceil() as u32).clamp(left + 1, width);
    let bottom = ((y1 * height as f32).ceil() as u32).clamp(top + 1, height);
    [left, top, right - left, bottom - top]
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
            display: Display::default(),
            film: None,
            previous: None,
            camera: None,
            revisions: None,
            region: None,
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
            display: self.display,
            samples,
            total,
            size: self.film.as_ref().map(|film| film.size),
            region: self.region,
            error: None,
        }
    }

    pub fn set_denoise(&mut self, enabled: bool) {
        self.denoise = enabled;
    }

    pub fn set_display(&mut self, display: Display) -> Result<(), String> {
        if !display.gains.iter().all(|gain| (0. ..=8.).contains(gain)) {
            return Err(
                "Invalid light group gain / ライトグループの強度が不正です / 灯光组强度无效".into(),
            );
        }
        self.display = display;
        Ok(())
    }

    pub fn set_region(&mut self, region: Option<[f32; 4]>) -> Result<(), String> {
        if region.is_some_and(|[x0, y0, x1, y1]| {
            ![x0, y0, x1, y1].iter().all(|v| (0. ..=1.).contains(v)) || x0 >= x1 || y0 >= y1
        }) {
            return Err("Invalid render region / レンダー領域が不正です / 渲染区域无效".into());
        }
        if self.region != region {
            self.region = region;
            // Invalidate exports immediately, including while an old pass is in flight.
            self.film = None;
            self.revisions = None;
        }
        Ok(())
    }

    pub fn needs_tick(&self, editor: &Editor) -> bool {
        self.film.as_ref().is_none_or(|film| {
            film.presented < film.total
                || film.displayed_denoise != self.denoise
                || film.displayed != Some(self.display)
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
        let scene = RenderScene::capture(editor)?;
        if self.film.is_none()
            || self.camera != camera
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

    pub fn encode_history<'a>(
        &'a self,
        editor: &Editor,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<crate::render_history::Source<'a>, String> {
        if self.revisions != Some(revisions(editor))
            || self.camera != RenderScene::ipr_camera(editor)
        {
            return Err(STALE_EXPORT.into());
        }
        let film = self.film.as_ref().filter(|film| film.presented > 0).ok_or(
            "Wait for an IPR sample / IPRサンプルの完了を待ってください / 请等待 IPR 采样完成",
        )?;
        // Ordered after all prior samples. Re-filter this exact film even if live denoise is off.
        if film.filtered_samples != film.samples {
            film.filtered
                .encode(encoder, &self.denoiser, [film.region[2], film.region[3]]);
        }
        Ok(crate::render_history::Source {
            raw: &film.buffer,
            denoised: &film.filtered.output,
            aovs: &film.aovs,
            size: film.size,
            samples: film.samples,
            gains: self.display.gains,
        })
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
        let [x, y, width, height] = film.region;
        let stride = u64::from(film.size[0]) * 16;
        let row_bytes = u64::from(width) * 16;
        let size = row_bytes * u64::from(height);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR HDR readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        // Queue ordering includes any sample already submitted, and excludes subsequent samples.
        let start = u64::from(y) * stride + u64::from(x) * 16;
        if row_bytes == stride {
            encoder.copy_buffer_to_buffer(&film.buffer, start, &buffer, 0, size);
        } else {
            for row in 0..u64::from(height) {
                encoder.copy_buffer_to_buffer(
                    &film.buffer,
                    start + row * stride,
                    &buffer,
                    row * row_bytes,
                    row_bytes,
                );
            }
        }
        let submission = queue.submit([encoder.finish()]);
        Ok(Readback {
            device: device.clone(),
            buffer,
            submission,
            size: [width, height],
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
            pass.dispatch_workgroups(film.region[2].div_ceil(8), film.region[3].div_ceil(8), 1);
        }
        film.samples += 1;
        true
    }

    pub fn encode_display(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        target_size: [u32; 2],
    ) {
        let Some(film) = &mut self.film else {
            return;
        };
        film.presented = film.samples;
        film.displayed_denoise = self.denoise;
        if film.displayed != Some(self.display) {
            let uniform = [
                self.display.gains,
                [self.display.view as u32 as f32, film.total as f32, 0., 0.],
            ];
            queue.write_buffer(&film.display_uniform, 0, bytemuck::cast_slice(&uniform));
            film.displayed = Some(self.display);
        }
        let filtered = self.denoise && self.display.view == View::Beauty;
        if filtered && film.samples > 0 && film.filtered_samples != film.samples {
            film.filtered
                .encode(encoder, &self.denoiser, [film.region[2], film.region[3]]);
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
        let image = if filtered {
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
        let region = pixel_region(pipeline.region, size);
        params[76] = region.map(|value| value as f32);
        params[75][2] = 1.;
        params[75][3] = 1.;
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
            size: film.size(),
            usage: storage,
            mapped_at_creation: false,
        });
        let guides = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR normal and depth"),
            size: film.size(),
            usage: storage,
            mapped_at_creation: false,
        });
        let aovs = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR albedo and light groups"),
            size: film.size() * 5,
            usage: storage,
            mapped_at_creation: false,
        });
        let display_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("IPR display controls"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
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
                &aovs,
            ],
        );
        let present = bind(
            pipeline.present.get_bind_group_layout(0),
            &[&film, &uniform, &guides, &stats, &aovs, &display_uniform],
        );
        let filtered =
            crate::denoise::FilteredFilm::new(device, &pipeline.denoiser, &film, &guides, &uniform);
        let present_filtered = bind(
            pipeline.present.get_bind_group_layout(0),
            &[
                &filtered.output,
                &uniform,
                &guides,
                &stats,
                &aovs,
                &display_uniform,
            ],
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
            aovs,
            present_filtered,
            filtered_samples: 0,
            displayed_denoise: false,
            displayed: None,
            display_uniform,
            size,
            region,
            samples: 0,
            presented: 0,
            total,
        })
    }
}
