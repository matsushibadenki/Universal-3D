//! Offscreen GPU/CPU comparison for the checked-in R0 fixture.
use crate::render_scene::RenderScene;
use serde::Serialize;
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

#[derive(Serialize)]
pub struct Comparison {
    pub size: [u32; 2],
    pub adapter: String,
    pub samples: u32,
    pub indirect: bool,
    pub glass: bool,
    pub frost: Option<f32>,
    pub caustics: Option<bool>,
    pub environment_only: bool,
    pub clear_coat: bool,
    pub layered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sss: Option<bool>,
    pub bvh_nodes: usize,
    pub unique_shapes: usize,
    pub instances: usize,
    pub cpu_center: [f32; 3],
    pub gpu_center: [f32; 3],
    pub max_absolute_error: f32,
    pub rgb_rmse: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<AdaptiveComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denoise: Option<DenoiseComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub light_groups: Option<LightGroupComparison>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipr_benchmark: Option<IprBenchmark>,
}

#[derive(Serialize)]
pub struct LightGroupComparison {
    pub beauty_center: [f32; 3],
    pub recomposed_center: [f32; 3],
    pub group_mean_rgb: [[f64; 3]; 4],
    pub max_absolute_error: f32,
    pub rgb_rmse: f64,
}

#[derive(Serialize)]
pub struct AdaptiveComparison {
    pub cpu_reference_samples: u32,
    pub fixed: ModeReport,
    pub adaptive: ModeReport,
}

#[derive(Serialize)]
pub struct DenoiseComparison {
    pub cpu_reference_samples: u32,
    pub raw_render_ms: f64,
    pub filter_ms: f64,
    pub raw_rgb_rmse: f64,
    pub filtered_rgb_rmse: f64,
    pub raw_max_absolute_error: f32,
    pub filtered_max_absolute_error: f32,
}

#[derive(Serialize)]
pub struct ModeReport {
    pub render_ms: f64,
    pub traced_samples: u64,
    pub min_pixel_samples: u32,
    pub max_pixel_samples: u32,
    pub mean_pixel_samples: f64,
    pub max_absolute_error: f32,
    pub rgb_rmse: f64,
}

#[derive(Serialize)]
pub struct IprBenchmark {
    pub cpu_reference_samples: u32,
    pub backend: String,
    pub instanced: bool,
    pub area_metal: bool,
    pub environment_hdr: bool,
    pub gpu_buffers: IprGpuBuffers,
    pub modes: Vec<IprMode>,
}

#[derive(Serialize)]
pub struct IprGpuBuffers {
    pub scene_and_settings_bytes: u64,
    pub beauty_bytes: u64,
    pub statistics_bytes: u64,
    pub guides_bytes: u64,
    pub aovs_bytes: u64,
    pub denoised_bytes: u64,
    pub total_bytes: u64,
    pub readback_bytes: u64,
}

#[derive(Serialize)]
pub struct IprMode {
    pub adaptive: bool,
    pub denoised: bool,
    #[serde(flatten)]
    pub measurement: ModeReport,
}

type Denoiser = (wgpu::ComputePipeline, crate::denoise::FilteredFilm);

pub async fn compare(
    samples: u32,
    instanced: bool,
    area_metal: bool,
    glass: bool,
    frost: Option<f32>,
    caustics: Option<bool>,
    environment_only: bool,
    clear_coat: bool,
    layered: bool,
    sss: Option<bool>,
    environment_hdr: bool,
    indirect: bool,
    adaptive_reference_samples: Option<u32>,
    denoise_reference_samples: Option<u32>,
    light_groups: bool,
    ipr_reference_samples: Option<u32>,
    progress: impl Fn(u32),
) -> Result<Comparison, String> {
    let benchmark = ipr_reference_samples.is_some();
    if benchmark && (adaptive_reference_samples.is_some() || denoise_reference_samples.is_some()) {
        return Err("Use iprReferenceSamples on its own for the four-mode benchmark".into());
    }
    let cpu_reference = ipr_reference_samples
        .or(adaptive_reference_samples)
        .or(denoise_reference_samples);
    let use_guides = benchmark || denoise_reference_samples.is_some();
    let use_aovs = benchmark || light_groups;
    let max_samples = if cpu_reference.is_some() { 256 } else { 64 };
    if !(1..=max_samples).contains(&samples)
        || cpu_reference.is_some_and(|count| count <= samples || count > 512)
        || matches!((adaptive_reference_samples, denoise_reference_samples), (Some(a), Some(b)) if a != b)
    {
        return Err("Invalid fixed or comparison reference sample counts".into());
    }
    let scene = RenderScene::fixed_scene(
        instanced,
        area_metal,
        environment_hdr,
        indirect,
        light_groups,
        glass,
        frost,
        caustics,
        environment_only,
        clear_coat,
        layered,
        sss,
    )?;
    let (acceleration, mut params, [width, height]) = scene.gpu_reference_inputs()?;
    params[75][2] = if use_guides { 1. } else { 0. };
    params[75][3] = if use_aovs { 1. } else { 0. };
    let pixels = (width * height) as usize;
    let byte_count = (pixels * std::mem::size_of::<[f32; 4]>()) as u64;
    let instance = wgpu::Instance::default();
    let adapter = instance
        .request_adapter(&Default::default())
        .await
        .map_err(string)?;
    let (device, queue) = adapter
        .request_device(&Default::default())
        .await
        .map_err(string)?;
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let upload = |label, contents, usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        })
    };
    let geometry = upload(
        "Reference triangles",
        bytemuck::cast_slice(&acceleration.triangles),
        wgpu::BufferUsages::STORAGE,
    );
    let settings = upload(
        "Reference settings",
        bytemuck::cast_slice(&params),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let nodes = upload(
        "Reference BVH",
        bytemuck::cast_slice(&acceleration.nodes),
        wgpu::BufferUsages::STORAGE,
    );
    let instances = upload(
        "Reference instances",
        bytemuck::cast_slice(&acceleration.instances),
        wgpu::BufferUsages::STORAGE,
    );
    let environment = upload(
        "Reference HDR",
        bytemuck::cast_slice(scene.environment_pixels()),
        wgpu::BufferUsages::STORAGE,
    );
    let allocate = |label, usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: byte_count,
            usage,
            mapped_at_creation: false,
        })
    };
    let output = allocate(
        "Reference linear RGBA",
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    );
    let statistics = allocate("Adaptive reference statistics", wgpu::BufferUsages::STORAGE);
    let guides = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Reference normal and depth"),
        size: if use_guides { byte_count } else { 16 },
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let aovs = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Reference albedo and light groups"),
        size: if use_aovs { byte_count * 5 } else { 80 },
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let filter = use_guides.then(|| {
        let pipeline = crate::denoise::pipeline(&device);
        let film =
            crate::denoise::FilteredFilm::new(&device, &pipeline, &output, &guides, &settings);
        (pipeline, film)
    });
    let readback = allocate(
        "Reference readback",
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Direct illumination reference"),
        source: wgpu::ShaderSource::Wgsl(include_str!("render_reference.wgsl").into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("Reference pixel compute"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    if let Some(error) = device.pop_error_scope().await {
        return Err(error.to_string());
    }

    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Reference bindings"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: geometry.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: settings.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: nodes.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: instances.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: environment.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: statistics.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: guides.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: aovs.as_entire_binding(),
            },
        ],
    });
    if let Some(error) = device.pop_error_scope().await {
        return Err(error.to_string());
    }
    let gpu = ReferenceGpu {
        device: &device,
        queue: &queue,
        pipeline: &pipeline,
        bindings: &bindings,
        settings: &settings,
        output: &output,
        readback: &readback,
        size: [width, height],
    };
    if cpu_reference.is_some() {
        gpu.run(params, 1, false, None, &|_| {})?;
        if benchmark || adaptive_reference_samples.is_some() {
            gpu.run(params, 1, true, None, &|_| {})?;
        }
        if let Some((pipeline, film)) = &filter {
            gpu.denoise(pipeline, film)?;
        }
    }
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let fixed = if cpu_reference.is_none() || benchmark {
        gpu.run(params, samples, false, None, &progress)
    } else {
        gpu.run(params, samples, false, None, &|_| {})
    };
    // Filter the captured fixed film before an optional adaptive run overwrites the GPU film.
    let denoised = if let (false, Ok(_), Some((pipeline, film))) = (benchmark, &fixed, &filter) {
        gpu.denoise(pipeline, film).map(Some)
    } else {
        Ok(None)
    };
    let groups = if light_groups && fixed.is_ok() {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Reference light groups readback"),
            size: aovs.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        gpu.read_into(&aovs, &staging).map(Some)
    } else {
        Ok(None)
    };
    let adaptive = if adaptive_reference_samples.is_some() {
        gpu.run(params, samples, true, None, &|_| {}).map(Some)
    } else {
        Ok(None)
    };
    let remaining_modes = (|| -> Result<Vec<Frame>, String> {
        let mut modes = Vec::new();
        if benchmark && fixed.is_ok() {
            for (offset, (adaptive, denoised)) in [(false, true), (true, false), (true, true)]
                .into_iter()
                .enumerate()
            {
                let start = (offset as u32 + 1) * samples;
                modes.push(gpu.run(
                    params,
                    samples,
                    adaptive,
                    filter.as_ref().filter(|_| denoised),
                    &|completed| progress(start + completed),
                )?);
            }
        }
        Ok(modes)
    })();
    if let Some(error) = device.pop_error_scope().await {
        return Err(error.to_string());
    }
    let remaining_modes = remaining_modes?;
    let fixed = fixed?;
    let adaptive = adaptive?;
    let denoised = denoised?;
    let cpu_samples = cpu_reference.unwrap_or(samples);
    let offsets: Vec<_> = (0..cpu_samples).map(sample_offset).collect();
    let mut reference = Vec::with_capacity(pixels);
    for index in 0..pixels {
        let x = index as u32 % width;
        let y = index as u32 / width;
        let mut cpu = [0.; 3];
        for &offset in &offsets {
            let sample = scene.reference_sample([x, y], offset)?;
            for (sum, channel) in cpu.iter_mut().zip(sample) {
                *sum += channel;
            }
        }
        reference.push(cpu.map(|sum| sum / cpu_samples as f32));
    }
    let fixed_report = fixed.report(&reference)?;
    let center = ((height / 2) * width + width / 2) as usize;
    let denoise = denoised
        .map(|frame| -> Result<_, String> {
            let filtered = frame.report(&reference)?;
            Ok(DenoiseComparison {
                cpu_reference_samples: cpu_samples,
                raw_render_ms: fixed_report.render_ms,
                filter_ms: filtered.render_ms,
                raw_rgb_rmse: fixed_report.rgb_rmse,
                filtered_rgb_rmse: filtered.rgb_rmse,
                raw_max_absolute_error: fixed_report.max_absolute_error,
                filtered_max_absolute_error: filtered.max_absolute_error,
            })
        })
        .transpose()?;
    let light_groups = groups?
        .map(|layers| compare_light_groups(&fixed.pixels, &layers, center))
        .transpose()?;
    let ipr_benchmark = if let (true, Some((_, film))) = (benchmark, &filter) {
        let scene_and_settings_bytes = [&geometry, &nodes, &instances, &environment, &settings]
            .into_iter()
            .map(wgpu::Buffer::size)
            .sum::<u64>();
        let gpu_buffers = IprGpuBuffers {
            scene_and_settings_bytes,
            beauty_bytes: output.size(),
            statistics_bytes: statistics.size(),
            guides_bytes: guides.size(),
            aovs_bytes: aovs.size(),
            denoised_bytes: film.output.size(),
            total_bytes: scene_and_settings_bytes
                + output.size()
                + statistics.size()
                + guides.size()
                + aovs.size()
                + film.output.size(),
            readback_bytes: readback.size()
                + if light_groups.is_some() {
                    aovs.size()
                } else {
                    0
                },
        };
        let modes = std::iter::once(&fixed)
            .chain(&remaining_modes)
            .map(|frame| {
                Ok(IprMode {
                    adaptive: frame.adaptive,
                    denoised: frame.filtered.is_some(),
                    measurement: frame.report(&reference)?,
                })
            })
            .collect::<Result<_, String>>()?;
        Some(IprBenchmark {
            cpu_reference_samples: cpu_samples,
            backend: format!("{:?}", adapter.get_info().backend),
            instanced,
            area_metal,
            environment_hdr,
            gpu_buffers,
            modes,
        })
    } else {
        None
    };
    Ok(Comparison {
        size: [width, height],
        adapter: adapter.get_info().name,
        samples,
        indirect,
        glass,
        frost,
        caustics,
        environment_only,
        clear_coat,
        layered,
        sss,
        bvh_nodes: acceleration.nodes.len(),
        unique_shapes: acceleration.shape_count,
        instances: acceleration.instances.len(),
        cpu_center: reference[center],
        gpu_center: mean(fixed.pixels[center]),
        max_absolute_error: fixed_report.max_absolute_error,
        rgb_rmse: fixed_report.rgb_rmse,
        denoise,
        light_groups,
        ipr_benchmark,
        adaptive: adaptive
            .map(|frame| -> Result<_, String> {
                Ok(AdaptiveComparison {
                    cpu_reference_samples: cpu_samples,
                    fixed: fixed_report,
                    adaptive: frame.report(&reference)?,
                })
            })
            .transpose()?,
    })
}

struct ReferenceGpu<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    pipeline: &'a wgpu::ComputePipeline,
    bindings: &'a wgpu::BindGroup,
    settings: &'a wgpu::Buffer,
    output: &'a wgpu::Buffer,
    readback: &'a wgpu::Buffer,
    size: [u32; 2],
}

struct Frame {
    pixels: Vec<[f32; 4]>,
    filtered: Option<Vec<[f32; 4]>>,
    render: Duration,
    budget: u32,
    adaptive: bool,
}

impl ReferenceGpu<'_> {
    fn run(
        &self,
        mut params: crate::render_scene::GpuParams,
        samples: u32,
        adaptive: bool,
        filter: Option<&Denoiser>,
        progress: &impl Fn(u32),
    ) -> Result<Frame, String> {
        params[75][1] = if adaptive { 1. } else { 0. };
        let started = Instant::now();
        let mut callback_time = Duration::ZERO;
        for index in 0..samples {
            configure_sample(&mut params, index);
            self.queue
                .write_buffer(self.settings, 0, bytemuck::cast_slice(&params));
            let mut encoder = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(self.pipeline);
                pass.set_bind_group(0, self.bindings, &[]);
                pass.dispatch_workgroups(self.size[0].div_ceil(8), self.size[1].div_ceil(8), 1);
            }
            if let Some((pipeline, film)) = filter {
                film.encode(&mut encoder, pipeline, self.size);
            }
            self.wait(self.queue.submit([encoder.finish()]))?;
            let after_gpu = Instant::now();
            progress(index + 1);
            callback_time += after_gpu.elapsed();
        }
        let render = started.elapsed() - callback_time;
        let pixels = self.read(self.output)?;
        let filtered = filter
            .map(|(_, film)| self.read(&film.output))
            .transpose()?;
        Ok(Frame {
            pixels,
            filtered,
            render,
            budget: samples,
            adaptive,
        })
    }

    fn denoise(
        &self,
        pipeline: &wgpu::ComputePipeline,
        film: &crate::denoise::FilteredFilm,
    ) -> Result<Frame, String> {
        let started = Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        film.encode(&mut encoder, pipeline, self.size);
        self.wait(self.queue.submit([encoder.finish()]))?;
        let render = started.elapsed();
        Ok(Frame {
            pixels: self.read(&film.output)?,
            filtered: None,
            render,
            budget: 1,
            adaptive: false,
        })
    }

    fn read(&self, source: &wgpu::Buffer) -> Result<Vec<[f32; 4]>, String> {
        self.read_into(source, self.readback)
    }

    fn read_into(
        &self,
        source: &wgpu::Buffer,
        readback: &wgpu::Buffer,
    ) -> Result<Vec<[f32; 4]>, String> {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(source, 0, readback, 0, source.size());
        let submission = self.queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.wait(submission)?;
        rx.recv_timeout(Duration::from_secs(1))
            .map_err(string)?
            .map_err(string)?;
        let bytes = slice.get_mapped_range();
        let pixels = bytes
            .chunks_exact(16)
            .map(|rgba| {
                std::array::from_fn(|i| {
                    f32::from_ne_bytes(rgba[i * 4..i * 4 + 4].try_into().expect("four-byte float"))
                })
            })
            .collect();
        drop(bytes);
        readback.unmap();
        Ok(pixels)
    }

    fn wait(&self, submission: wgpu::SubmissionIndex) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(10)),
            })
            .map_err(string)?;
        Ok(())
    }
}

fn compare_light_groups(
    beauty: &[[f32; 4]],
    layers: &[[f32; 4]],
    center: usize,
) -> Result<LightGroupComparison, String> {
    if layers.len() != beauty.len() * 5 || beauty.is_empty() {
        return Err("Invalid light group readback size".into());
    }
    let mut group_mean_rgb = [[0f64; 3]; 4];
    let mut recomposed_center = [0.; 3];
    let mut maximum = 0f32;
    let mut squared = 0f64;
    for (index, (&pixel, aov)) in beauty.iter().zip(layers.chunks_exact(5)).enumerate() {
        let mut combined = [0.; 3];
        for (group, layer) in aov[1..].iter().enumerate() {
            for channel in 0..3 {
                if !layer[channel].is_finite() {
                    return Err("Non-finite light group result".into());
                }
                group_mean_rgb[group][channel] += f64::from(layer[channel] / pixel[3]);
                combined[channel] += layer[channel];
            }
        }
        let recomposed = combined.map(|sum| sum / pixel[3]);
        for (original, recomposed) in mean(pixel).into_iter().zip(recomposed) {
            let error = (original - recomposed).abs();
            maximum = maximum.max(error);
            squared += f64::from(error).powi(2);
        }
        if index == center {
            recomposed_center = recomposed;
        }
    }
    for group in &mut group_mean_rgb {
        for channel in group {
            *channel /= beauty.len() as f64;
        }
    }
    Ok(LightGroupComparison {
        beauty_center: mean(beauty[center]),
        recomposed_center,
        group_mean_rgb,
        max_absolute_error: maximum,
        rgb_rmse: (squared / (beauty.len() * 3) as f64).sqrt(),
    })
}

fn mean(rgba: [f32; 4]) -> [f32; 3] {
    [rgba[0], rgba[1], rgba[2]].map(|channel| channel / rgba[3])
}

impl Frame {
    fn report(&self, reference: &[[f32; 3]]) -> Result<ModeReport, String> {
        let mut squared = 0.;
        let mut max_absolute_error = 0f32;
        let mut traced_samples = 0u64;
        let mut min_pixel_samples = self.budget;
        let mut max_pixel_samples = 0;
        let colors = self.filtered.as_ref().unwrap_or(&self.pixels);
        for ((&rgba, &color), &cpu) in self.pixels.iter().zip(colors).zip(reference) {
            let count = rgba[3];
            if !(1. ..=self.budget as f32).contains(&count)
                || count.fract() != 0.
                || (!self.adaptive && count != self.budget as f32)
            {
                return Err("Invalid reference pixel sample count".into());
            }
            traced_samples += count as u64;
            min_pixel_samples = min_pixel_samples.min(count as u32);
            max_pixel_samples = max_pixel_samples.max(count as u32);
            for (a, b) in cpu.into_iter().zip(mean(color)) {
                if !a.is_finite() || !b.is_finite() {
                    return Err("Reference render produced non-finite color".into());
                }
                let delta = (a - b).abs();
                squared += f64::from(delta).powi(2);
                max_absolute_error = max_absolute_error.max(delta);
            }
        }
        Ok(ModeReport {
            render_ms: self.render.as_secs_f64() * 1000.,
            traced_samples,
            min_pixel_samples,
            max_pixel_samples,
            mean_pixel_samples: traced_samples as f64 / self.pixels.len() as f64,
            max_absolute_error,
            rgb_rmse: (squared / (self.pixels.len() * 3) as f64).sqrt(),
        })
    }
}

pub(crate) fn sample_offset(index: u32) -> [f32; 18] {
    fn radical_inverse(mut index: u32, base: u32) -> f32 {
        let mut factor = 1. / base as f32;
        let mut fraction = 0.;
        while index != 0 {
            fraction += (index % base) as f32 * factor;
            index /= base;
            factor /= base as f32;
        }
        fraction
    }
    if index == 0 {
        [0.5; 18]
    } else {
        [
            2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61,
        ]
        .map(|base| radical_inverse(index + 1, base))
    }
}

pub(crate) fn configure_sample(params: &mut crate::render_scene::GpuParams, index: u32) {
    set_sample_params(params, index, sample_offset(index));
}

fn set_sample_params(params: &mut crate::render_scene::GpuParams, index: u32, offset: [f32; 18]) {
    params[6][0] = offset[0];
    params[6][1] = offset[1];
    params[6][3] = index as f32;
    params[5][0] = offset[2];
    params[5][1] = offset[3];
    params[71][1] = offset[4];
    params[71][2] = offset[5];
    params[72][..3].copy_from_slice(&offset[6..9]);
    params[73].copy_from_slice(&offset[9..13]);
    params[74].copy_from_slice(&offset[13..17]);
    params[75][0] = offset[17];
}

fn string(error: impl std::fmt::Display) -> String {
    error.to_string()
}
