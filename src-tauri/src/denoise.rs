pub struct FilteredFilm {
    pub output: wgpu::Buffer,
    bindings: wgpu::BindGroup,
}

pub fn pipeline(device: &wgpu::Device) -> wgpu::ComputePipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("IPR joint bilateral shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("denoise.wgsl").into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("IPR denoise"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl FilteredFilm {
    pub fn new(
        device: &wgpu::Device,
        pipeline: &wgpu::ComputePipeline,
        raw: &wgpu::Buffer,
        guides: &wgpu::Buffer,
        uniform: &wgpu::Buffer,
    ) -> Self {
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Denoised linear film"),
            size: raw.size(),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let entries: Vec<_> = [raw, guides, uniform, &output]
            .into_iter()
            .enumerate()
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Denoise bindings"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Self { output, bindings }
    }

    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        [width, height]: [u32; 2],
    ) {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
    }
}
