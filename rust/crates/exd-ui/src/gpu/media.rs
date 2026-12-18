//! The native renderer for RGBA images and imported NV12 surfaces.
use std::{collections::HashMap, fmt, sync::Arc};

use bytemuck::{Pod, Zeroable};
use exd_media::{Bitmap, NativeFrame};
use iced::{Rectangle, advanced::graphics::Viewport, widget::shader};
use iced_wgpu::primitive::{Pipeline, Primitive};
use wgpu::{
    util::{BufferInitDescriptor, DeviceExt},
    *,
};

#[cfg(target_os = "macos")]
use std::{cell::RefCell, sync::Mutex};

#[cfg(target_os = "macos")]
thread_local! {
    static FRAMES_IN_PRESENT: RefCell<Vec<Arc<Planes>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
pub(crate) enum Source {
    Image(Arc<Bitmap>),
    Video(Arc<NativeFrame>),
}

impl Source {
    fn key(&self) -> usize {
        match self {
            Self::Image(image) => Arc::as_ptr(image) as usize,
            Self::Video(frame) => Arc::as_ptr(frame) as usize,
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Image(image) => (image.width, image.height),
            Self::Video(frame) => (frame.info.width, frame.info.height),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Picture {
    pub source: Source,
    pub radius: f32,
    pub progress: Option<f32>,
    pub cover: bool,
}

impl fmt::Debug for Picture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Picture")
            .field("dimensions", &self.source.dimensions())
            .finish()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    shape: [f32; 4],
    crop: [f32; 4],
    levels: [f32; 4],
}

struct SurfaceImage {
    views: (TextureView, TextureView),
    // Holding the source prevents key reuse while the corresponding GPU data is alive.
    _source: Source,
    #[cfg(target_os = "macos")]
    planes: Option<Arc<Planes>>,
}

#[cfg(target_os = "macos")]
struct Planes {
    _pixel: Arc<NativeFrame>,
    _luma: exd_media::MetalPlane,
    _chroma: exd_media::MetalPlane,
}

struct Draw {
    bind: BindGroup,
    #[cfg(target_os = "macos")]
    planes: Option<Arc<Planes>>,
    used: bool,
}

pub(crate) struct MediaPipeline {
    pipeline: RenderPipeline,
    layout: BindGroupLayout,
    sampler: Sampler,
    images: HashMap<usize, (SurfaceImage, bool)>,
    draws: HashMap<(usize, [u32; 8]), Draw>,
    #[cfg(target_os = "macos")]
    cache: Mutex<Option<exd_media::MetalCache>>,
    srgb: bool,
}

impl Pipeline for MediaPipeline {
    fn new(device: &Device, _: &Queue, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("exDesktop media WGSL"),
            source: ShaderSource::Wgsl(include_str!("media.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("exDesktop native media"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            images: HashMap::new(),
            draws: HashMap::new(),
            #[cfg(target_os = "macos")]
            cache: Mutex::new(None),
            srgb: format.is_srgb(),
        }
    }

    fn trim(&mut self) {
        self.images.retain(|_, (_, used)| std::mem::take(used));
        self.draws.retain(|_, draw| std::mem::take(&mut draw.used));
        #[cfg(target_os = "macos")]
        if self.images.is_empty()
            && let Ok(Some(cache)) = self.cache.get_mut()
        {
            cache.flush();
        }
    }
}

impl MediaPipeline {
    fn prepare_draw(
        &mut self,
        device: &Device,
        queue: &Queue,
        picture: &Picture,
        width: f32,
        height: f32,
        radius: f32,
    ) -> Result<BindGroup, String> {
        let image_key = picture.source.key();
        let params = picture.params(width, height, radius, self.srgb);
        let key = (image_key, picture.draw_key(width, height, radius));
        if !self.images.contains_key(&image_key) {
            let image = match &picture.source {
                Source::Image(image) => rgba(device, queue, image),
                Source::Video(frame) => self.nv12(device, frame)?,
            };
            self.images.insert(image_key, (image, true));
        }
        let Some((image, used)) = self.images.get_mut(&image_key) else {
            return Err("missing media texture".into());
        };
        *used = true;
        let draw = self.draws.entry(key).or_insert_with(|| {
            let uniform = device.create_buffer_init(&BufferInitDescriptor {
                label: Some("media shader parameters"),
                contents: bytemuck::bytes_of(&params),
                usage: BufferUsages::UNIFORM,
            });
            let bind = device.create_bind_group(&BindGroupDescriptor {
                label: Some("media plane bindings"),
                layout: &self.layout,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: BindingResource::TextureView(&image.views.0),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: BindingResource::TextureView(&image.views.1),
                    },
                    BindGroupEntry {
                        binding: 2,
                        resource: BindingResource::Sampler(&self.sampler),
                    },
                    BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    },
                ],
            });
            Draw {
                bind,
                #[cfg(target_os = "macos")]
                planes: image.planes.clone(),
                used: true,
            }
        });
        draw.used = true;
        Ok(draw.bind.clone())
    }

    #[cfg(target_os = "macos")]
    fn nv12(&self, device: &Device, frame: &Arc<NativeFrame>) -> Result<SurfaceImage, String> {
        use foreign_types::ForeignType;
        use wgpu::hal::api::Metal;

        let mut cache = self.cache.lock().map_err(|err| err.to_string())?;
        if cache.is_none() {
            // SAFETY: The HAL guard and raw-device lock keep this compositor's
            // MTLDevice valid while CVMetalTextureCache retains it.
            let metal =
                unsafe { device.as_hal::<Metal>() }.ok_or("NV12 requires a Metal device")?;
            let raw = metal.raw_device().lock();
            // SAFETY: The HAL guard and raw-device lock keep the MTLDevice
            // alive for this synchronous call; the texture cache retains it.
            let cache_new = unsafe { exd_media::MetalCache::from_device(raw.as_ptr().cast()) };
            *cache = Some(cache_new.map_err(|err| err.to_string())?);
        }
        let cache = cache.as_ref().ok_or("CVMetalTextureCache missing")?;
        let luma = cache.plane(frame, 0).map_err(|err| err.to_string())?;
        let chroma = cache.plane(frame, 1).map_err(|err| err.to_string())?;
        let wrap = |plane: &exd_media::MetalPlane, size: (u32, u32), format| {
            let raw = plane.retain_metal().ok_or("missing native Metal texture")?;
            let size = Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            };
            let desc = TextureDescriptor {
                label: Some("CVMetalTextureCache NV12 plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            // SAFETY: CoreVideo returned a +1 MTLTexture of this exact format and
            // geometry from the same Metal device. The decoded pixels are initialized.
            let wrapped = unsafe {
                let raw = metal::Texture::from_ptr(raw.as_ptr().cast());
                let texture = hal::metal::Device::texture_from_raw(
                    raw,
                    format,
                    metal::MTLTextureType::D2,
                    1,
                    1,
                    size.into(),
                );
                device.create_texture_from_hal::<Metal>(texture, &desc)
            };
            Ok::<_, &'static str>(wrapped.create_view(&Default::default()))
        };
        let views = (
            wrap(
                &luma,
                (frame.info.width, frame.info.height),
                TextureFormat::R8Unorm,
            )?,
            wrap(
                &chroma,
                (frame.info.uv_width, frame.info.uv_height),
                TextureFormat::Rg8Unorm,
            )?,
        );
        Ok(SurfaceImage {
            views,
            _source: Source::Video(frame.clone()),
            planes: Some(Arc::new(Planes {
                _pixel: frame.clone(),
                _luma: luma,
                _chroma: chroma,
            })),
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn nv12(&self, _: &Device, _: &Arc<NativeFrame>) -> Result<SurfaceImage, String> {
        Err("NV12 native import is unavailable on this platform".into())
    }
}

fn rgba(device: &Device, queue: &Queue, image: &Arc<Bitmap>) -> SurfaceImage {
    let texture = super::kawase::texture(
        device,
        "decoded RGBA image",
        (image.width, image.height),
        TextureFormat::Rgba8UnormSrgb,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    queue.write_texture(
        texture.as_image_copy(),
        &image.pixels,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(image.width * 4),
            rows_per_image: Some(image.height),
        },
        texture.size(),
    );
    let view = texture.create_view(&Default::default());
    SurfaceImage {
        views: (view.clone(), view),
        _source: Source::Image(image.clone()),
        #[cfg(target_os = "macos")]
        planes: None,
    }
}

impl Picture {
    fn draw_key(&self, width: f32, height: f32, radius: f32) -> [u32; 8] {
        [
            width.to_bits(),
            height.to_bits(),
            radius.to_bits(),
            self.progress.unwrap_or(-1.).to_bits(),
            u32::from(self.cover),
            0,
            0,
            0,
        ]
    }

    fn params(&self, width: f32, height: f32, radius: f32, srgb: bool) -> Params {
        let (iw, ih) = self.source.dimensions();
        let scale = if self.cover {
            (width / iw as f32).max(height / ih as f32)
        } else {
            0.
        };
        let crop = if self.cover {
            [width / (iw as f32 * scale), height / (ih as f32 * scale)]
        } else {
            [1., 1.]
        };
        let [is_video, bt709, full] = match &self.source {
            Source::Image(_) => [false, false, true],
            Source::Video(frame) => [true, frame.info.bt709 != 0, frame.info.full_range()],
        };
        Params {
            shape: [width, height, radius, self.progress.unwrap_or(-1.)],
            crop: [crop[0], crop[1], f32::from(is_video), f32::from(bt709)],
            levels: [
                if full { 0. } else { 16. / 255. },
                if full { 1. } else { 255. / 219. },
                if full { 1. } else { 255. / 224. },
                f32::from(srgb),
            ],
        }
    }
}

#[derive(Debug)]
pub(crate) struct PreparedPicture {
    picture: Picture,
    bounds: std::sync::OnceLock<[u32; 8]>,
}

impl<Message> shader::Program<Message> for PreparedPicture {
    type State = ();
    type Primitive = Self;
    fn draw(&self, _: &(), _: iced::mouse::Cursor, _: Rectangle) -> Self {
        Self::new(self.picture.clone())
    }
}

impl PreparedPicture {
    pub fn new(picture: Picture) -> Self {
        Self {
            picture,
            bounds: std::sync::OnceLock::new(),
        }
    }
}

impl Primitive for PreparedPicture {
    type Pipeline = MediaPipeline;

    fn prepare(
        &self,
        pipeline: &mut MediaPipeline,
        device: &Device,
        queue: &Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor();
        let (width, height, radius) = (
            bounds.width * scale,
            bounds.height * scale,
            self.picture.radius * scale,
        );
        if width <= 0. || height <= 0. {
            return;
        }
        match pipeline.prepare_draw(device, queue, &self.picture, width, height, radius) {
            Ok(_) => {
                let _ = self
                    .bounds
                    .set(self.picture.draw_key(width, height, radius));
            }
            Err(err) => eprintln!("media GPU import: {err}"),
        }
    }

    fn draw(&self, pipeline: &MediaPipeline, pass: &mut RenderPass<'_>) -> bool {
        if let Some(key) = self.bounds.get()
            && let Some(draw) = pipeline.draws.get(&(self.picture.source.key(), *key))
        {
            #[cfg(target_os = "macos")]
            if let Some(planes) = &draw.planes {
                FRAMES_IN_PRESENT.with_borrow_mut(|frames| frames.push(planes.clone()));
            }
            pass.set_pipeline(&pipeline.pipeline);
            pass.set_bind_group(0, &draw.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        true
    }
}

pub(crate) fn complete_video_frame(queue: &Queue) {
    #[cfg(target_os = "macos")]
    {
        let frames = FRAMES_IN_PRESENT.take();
        if !frames.is_empty() {
            queue.on_submitted_work_done(move || drop(frames));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = queue;
}

/// Verify a native decoded frame with the same NV12 shader used by the window.
pub async fn check_frame(frame: Arc<NativeFrame>) -> Result<(), super::GpuError> {
    use super::{GpuError, READBACK_TIMEOUT, adapter, device, instance, print_adapter};
    use std::sync::atomic::Ordering;
    let hardware = instance();
    let adapter = adapter(&hardware, None).await?;
    print_adapter("check-media-gpu", &adapter.get_info());
    let (device, queue, errors) = device(&adapter).await?;
    device.push_error_scope(ErrorFilter::Validation);
    let pipeline_format = TextureFormat::Rgba8Unorm;
    let target = super::kawase::texture(
        &device,
        "NV12 diagnostic output",
        (128, 128),
        pipeline_format,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
    );
    let view = target.create_view(&Default::default());
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("video GPU readback"),
        size: 128 * 128 * 4,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut pipeline = MediaPipeline::new(&device, &queue, pipeline_format);
    let picture = Picture {
        source: Source::Video(frame),
        radius: 36.,
        progress: None,
        cover: true,
    };
    let drawable = PreparedPicture::new(picture);
    let viewport = Viewport::with_physical_size(iced::Size::new(128, 128), 1.);
    drawable.prepare(
        &mut pipeline,
        &device,
        &queue,
        &Rectangle::new(iced::Point::ORIGIN, iced::Size::new(128., 128.)),
        &viewport,
    );
    if drawable.bounds.get().is_none() {
        return Err(GpuError::Verify(
            "native video texture import failed".into(),
        ));
    }
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::TRANSPARENT),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        drawable.draw(&pipeline, &mut pass);
    }
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(512),
                rows_per_image: Some(128),
            },
        },
        target.size(),
    );
    let submission = queue.submit([encoder.finish()]);
    complete_video_frame(&queue);
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    slice.map_async(MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device
        .poll(PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(READBACK_TIMEOUT),
        })
        .map_err(|err| GpuError::Verify(err.to_string()))?;
    rx.recv_timeout(READBACK_TIMEOUT)
        .map_err(|err| GpuError::Verify(err.to_string()))?
        .map_err(|err| GpuError::Verify(err.to_string()))?;
    if let Some(err) = device.pop_error_scope().await {
        return Err(GpuError::Verify(err.to_string()));
    }
    let bytes = slice.get_mapped_range();
    let colored = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| {
            p[3] > 200
                && p[..3]
                    .iter()
                    .max()
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(p[..3].iter().min().copied().unwrap_or(0))
                    > 20
        })
        .count();
    let errors = errors.load(Ordering::Relaxed);
    if errors != 0 || colored < 200 || bytes[3] != 0 {
        return Err(GpuError::Verify(format!(
            "invalid NV12 pixels: chromatic={colored} corner_alpha={} errors={errors}",
            bytes[3]
        )));
    }
    println!(
        "CVMetalTextureCache imported R8Unorm and RG8Unorm; WGSL NV12 to RGB colored_pixels={colored} corner_alpha={} validation_errors={errors}",
        bytes[3]
    );
    Ok(())
}
