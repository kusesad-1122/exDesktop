//! Downsample a GPU backdrop band, reconstruct it and composite a tinted mask.
use bytemuck::{Pod, Zeroable};
use iced::{Color, Rectangle, advanced::graphics::Viewport};
use iced_wgpu::primitive::{Pipeline, Primitive};
use wgpu::util::{BufferInitDescriptor, DeviceExt};
use wgpu::*;

const PADDING: u32 = 18;
const DOWNSAMPLE: u32 = 4;
const BLUR_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq)]
struct Params {
    inverse_source: [f32; 2],
    dimensions: [f32; 2],
    tint: [f32; 4],
    radius: f32,
    intensity: f32,
    pad: [f32; 2],
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Glass {
    pub panel: usize,
    pub tint: Color,
    pub radius: f32,
}

impl Glass {
    pub(crate) fn new(panel: usize, tint: Color, radius: f32) -> Self {
        Self {
            panel,
            tint,
            radius,
        }
    }
}

struct Cache {
    backdrop: Texture,
    reduced: TextureView,
    down_params: Buffer,
    up_params: Buffer,
    down_group: BindGroup,
    up_group: BindGroup,
    size: (u32, u32),
    params: Option<Params>,
}

pub(crate) struct Kawase {
    device: Device,
    queue: Queue,
    layout: BindGroupLayout,
    sampler: Sampler,
    down: RenderPipeline,
    up: RenderPipeline,
    format: TextureFormat,
    bands: [Option<Cache>; 2],
    panels: [Panel; 2],
    touched: [bool; 2],
}

#[derive(Clone, Copy, Default)]
struct Panel {
    bounds: Rectangle<u32>,
    height: u32,
    width: u32,
}

pub(crate) fn texture(
    device: &Device,
    label: &str,
    size: (u32, u32),
    format: TextureFormat,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn bind(
    device: &Device,
    layout: &BindGroupLayout,
    sampler: &Sampler,
    source: &TextureView,
    params: &Buffer,
) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("Kawase band bindings"),
        layout,
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(source),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::Sampler(sampler),
            },
            BindGroupEntry {
                binding: 2,
                resource: params.as_entire_binding(),
            },
        ],
    })
}

fn pipeline(
    device: &Device,
    layout: &PipelineLayout,
    shader: &ShaderModule,
    entry: &'static str,
    format: TextureFormat,
    blend: Option<BlendState>,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("fullscreen"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(ColorTargetState {
                format,
                blend,
                write_mask: ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

impl Pipeline for Kawase {
    fn new(device: &Device, queue: &Queue, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Dual Kawase WGSL"),
            source: ShaderSource::Wgsl(include_str!("blur.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Kawase"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    count: None,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    count: None,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                },
                BindGroupLayoutEntry {
                    binding: 2,
                    visibility: ShaderStages::FRAGMENT,
                    count: None,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(size_of::<Params>() as u64),
                    },
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("Kawase pipeline layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("Kawase linear"),
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let down = pipeline(
            device,
            &pipeline_layout,
            &shader,
            "downsample",
            BLUR_FORMAT,
            None,
        );
        let up = pipeline(
            device,
            &pipeline_layout,
            &shader,
            "upsample",
            format,
            Some(BlendState::ALPHA_BLENDING),
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            layout,
            sampler,
            down,
            up,
            format,
            bands: [None, None],
            panels: Default::default(),
            touched: [false; 2],
        }
    }

    fn trim(&mut self) {
        for (band, touched) in self.bands.iter_mut().zip(&mut self.touched) {
            if !std::mem::take(touched) {
                *band = None;
            }
        }
    }
}

impl Kawase {
    fn allocate(&self, size: (u32, u32)) -> Cache {
        let backdrop = texture(
            &self.device,
            "panel backdrop",
            size,
            self.format,
            TextureUsages::COPY_DST | TextureUsages::TEXTURE_BINDING,
        );
        let down = texture(
            &self.device,
            "Kawase reduced",
            (size.0.div_ceil(DOWNSAMPLE), size.1.div_ceil(DOWNSAMPLE)),
            BLUR_FORMAT,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        );
        let source = backdrop.create_view(&Default::default());
        let reduced = down.create_view(&Default::default());
        let params = || {
            self.device.create_buffer_init(&BufferInitDescriptor {
                label: Some("Kawase parameters"),
                contents: bytemuck::bytes_of(&Params::zeroed()),
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            })
        };
        let down_params = params();
        let up_params = params();
        let down_group = bind(
            &self.device,
            &self.layout,
            &self.sampler,
            &source,
            &down_params,
        );
        let up_group = bind(
            &self.device,
            &self.layout,
            &self.sampler,
            &reduced,
            &up_params,
        );
        Cache {
            backdrop,
            reduced,
            down_params,
            up_params,
            down_group,
            up_group,
            size,
            params: None,
        }
    }

    pub(crate) fn prepare_panel(
        &mut self,
        panel: usize,
        bounds: Rectangle<u32>,
        radius: f32,
        tint: [f32; 4],
        intensity: f32,
        frame: (u32, u32),
    ) {
        let x = bounds.x.saturating_sub(PADDING);
        let y = bounds.y.saturating_sub(PADDING);
        // Use a symmetric guard band at both ends so the reconstruction samples
        // the exact covered region without edge offset.
        let padx = (bounds.x - x).min(frame.0.saturating_sub(bounds.x + bounds.width));
        let pady = (bounds.y - y).min(frame.1.saturating_sub(bounds.y + bounds.height));
        let size = (bounds.width + 2 * padx, bounds.height + 2 * pady);
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        self.touched[panel] = true;
        self.panels[panel] = Panel {
            bounds: Rectangle {
                x: bounds.x - padx,
                y: bounds.y - pady,
                ..bounds
            },
            width: bounds.width,
            height: bounds.height,
        };
        if self.bands[panel]
            .as_ref()
            .is_none_or(|band| band.size != size)
        {
            self.bands[panel] = Some(self.allocate(size));
        }
        let Some(band) = &mut self.bands[panel] else {
            return;
        };
        let mut params = Params {
            inverse_source: [1. / size.0 as f32, 1. / size.1 as f32],
            dimensions: [bounds.width as f32, bounds.height as f32],
            tint,
            radius,
            intensity,
            pad: [padx as f32, pady as f32],
        };
        if band.params == Some(params) {
            return;
        }
        band.params = Some(params);
        self.queue
            .write_buffer(&band.down_params, 0, bytemuck::bytes_of(&params));
        params.inverse_source = [
            1. / size.0.div_ceil(DOWNSAMPLE) as f32,
            1. / size.1.div_ceil(DOWNSAMPLE) as f32,
        ];
        self.queue
            .write_buffer(&band.up_params, 0, bytemuck::bytes_of(&params));
    }

    pub(crate) fn render_panel(
        &self,
        panel: usize,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        bounds: Rectangle<u32>,
    ) {
        let Some(band) = &self.bands[panel] else {
            return;
        };
        let extent = band.backdrop.size();
        let from = self.panels[panel];
        if from.width != bounds.width || from.height != bounds.height {
            return;
        }
        encoder.copy_texture_to_texture(
            TexelCopyTextureInfo {
                texture: target.texture(),
                mip_level: 0,
                origin: Origin3d {
                    x: from.bounds.x,
                    y: from.bounds.y,
                    z: 0,
                },
                aspect: TextureAspect::All,
            },
            band.backdrop.as_image_copy(),
            extent,
        );
        draw(
            encoder,
            "Kawase downsample",
            &band.reduced,
            LoadOp::Clear(wgpu::Color::BLACK),
            &self.down,
            &band.down_group,
            None,
        );
        draw(
            encoder,
            "Kawase upsample and tint",
            target,
            LoadOp::Load,
            &self.up,
            &band.up_group,
            Some(bounds),
        );
    }
}

fn draw(
    encoder: &mut CommandEncoder,
    label: &str,
    target: &TextureView,
    load: LoadOp<wgpu::Color>,
    pipe: &RenderPipeline,
    bindings: &BindGroup,
    viewport: Option<Rectangle<u32>>,
) {
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load,
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    if let Some(r) = viewport {
        pass.set_viewport(
            r.x as f32,
            r.y as f32,
            r.width as f32,
            r.height as f32,
            0.,
            1.,
        );
        pass.set_scissor_rect(r.x, r.y, r.width, r.height);
    }
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, bindings, &[]);
    pass.draw(0..3, 0..1);
}

impl Primitive for Glass {
    type Pipeline = Kawase;

    fn prepare(
        &self,
        pipeline: &mut Kawase,
        _: &Device,
        _: &Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor();
        let target = Rectangle {
            x: 0.,
            y: 0.,
            width: viewport.physical_width() as f32,
            height: viewport.physical_height() as f32,
        };
        if let Some(bounds) = (*bounds * scale)
            .intersection(&target)
            .and_then(Rectangle::snap)
        {
            pipeline.prepare_panel(
                self.panel,
                bounds,
                self.radius * scale,
                self.tint.into_linear(),
                0.58,
                (viewport.physical_width(), viewport.physical_height()),
            );
        }
    }

    fn render(
        &self,
        pipeline: &Kawase,
        encoder: &mut CommandEncoder,
        target: &TextureView,
        bounds: &Rectangle<u32>,
    ) {
        pipeline.render_panel(self.panel, encoder, target, *bounds);
    }
}
