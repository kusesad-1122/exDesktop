//! Iced rendering with Metal-only selection on macOS and copyable GPU bands.
use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use iced::{
    Background, Color, Font, Pixels, Point, Rectangle, Transformation,
    advanced::{self, graphics},
};
use iced_wgpu::{
    Engine,
    graphics::{Shell, Viewport, compositor},
    primitive,
};
use wgpu::{self, TextureUsages};

use super::{adapter, device, instance, print_adapter};

#[derive(Debug, Clone)]
pub(crate) struct FrameInfo {
    pub at: Instant,
    pub blur: bool,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub errors: usize,
}

thread_local! {
    static METRICS: RefCell<Vec<FrameInfo>> = const { RefCell::new(Vec::new()) };
    static LAST: RefCell<Option<FrameInfo>> = const { RefCell::new(None) };
    static STARTUP: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Start timing the first successful surface present from the desktop entry point.
pub fn mark_startup() {
    STARTUP.set(Some(Instant::now()));
}

pub(crate) fn take_metrics() -> Vec<FrameInfo> {
    METRICS.take()
}

pub(crate) fn frame_info() -> Option<FrameInfo> {
    LAST.with_borrow(Clone::clone)
}

pub(crate) struct Renderer {
    inner: iced_wgpu::Renderer,
    glass: bool,
}

impl compositor::Default for Renderer {
    type Compositor = Compositor;
}

impl advanced::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.inner.start_layer(bounds);
    }
    fn end_layer(&mut self) {
        self.inner.end_layer();
    }
    fn start_transformation(&mut self, transformation: Transformation) {
        self.inner.start_transformation(transformation);
    }
    fn end_transformation(&mut self) {
        self.inner.end_transformation();
    }
    fn fill_quad(&mut self, quad: advanced::renderer::Quad, background: impl Into<Background>) {
        self.inner.fill_quad(quad, background);
    }
    fn reset(&mut self, bounds: Rectangle) {
        self.glass = false;
        self.inner.reset(bounds);
    }
    fn allocate_image(
        &mut self,
        handle: &advanced::image::Handle,
        callback: impl FnOnce(Result<advanced::image::Allocation, advanced::image::Error>)
        + Send
        + 'static,
    ) {
        self.inner.allocate_image(handle, callback);
    }
}

impl advanced::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = <iced_wgpu::Renderer as advanced::text::Renderer>::Paragraph;
    type Editor = <iced_wgpu::Renderer as advanced::text::Renderer>::Editor;
    const ICON_FONT: Font = iced_wgpu::Renderer::ICON_FONT;
    const CHECKMARK_ICON: char = iced_wgpu::Renderer::CHECKMARK_ICON;
    const ARROW_DOWN_ICON: char = iced_wgpu::Renderer::ARROW_DOWN_ICON;
    const ICED_LOGO: char = iced_wgpu::Renderer::ICED_LOGO;
    const SCROLL_UP_ICON: char = iced_wgpu::Renderer::SCROLL_UP_ICON;
    const SCROLL_DOWN_ICON: char = iced_wgpu::Renderer::SCROLL_DOWN_ICON;
    const SCROLL_LEFT_ICON: char = iced_wgpu::Renderer::SCROLL_LEFT_ICON;
    const SCROLL_RIGHT_ICON: char = iced_wgpu::Renderer::SCROLL_RIGHT_ICON;

    fn default_font(&self) -> Font {
        self.inner.default_font()
    }
    fn default_size(&self) -> Pixels {
        self.inner.default_size()
    }
    fn fill_paragraph(&mut self, text: &Self::Paragraph, p: Point, color: Color, clip: Rectangle) {
        self.inner.fill_paragraph(text, p, color, clip);
    }
    fn fill_editor(&mut self, editor: &Self::Editor, p: Point, color: Color, clip: Rectangle) {
        self.inner.fill_editor(editor, p, color, clip);
    }
    fn fill_text(&mut self, text: advanced::Text, p: Point, color: Color, clip: Rectangle) {
        self.inner.fill_text(text, p, color, clip);
    }
}

impl primitive::Renderer for Renderer {
    fn draw_primitive(&mut self, bounds: Rectangle, primitive: impl primitive::Primitive) {
        self.glass |= std::any::Any::type_id(&primitive) == std::any::TypeId::of::<super::Glass>();
        self.inner.draw_primitive(bounds, primitive);
    }
}

impl advanced::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &advanced::svg::Handle) -> iced::Size<u32> {
        self.inner.measure_svg(handle)
    }

    fn draw_svg(&mut self, svg: advanced::svg::Svg, bounds: Rectangle, clip: Rectangle) {
        self.inner.draw_svg(svg, bounds, clip);
    }
}

pub(crate) struct Surface {
    native: wgpu::Surface<'static>,
    copy_source: bool,
    scene: Option<wgpu::TextureView>,
}

pub(crate) struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    device: wgpu::Device,
    queue: wgpu::Queue,
    engine: Engine,
    settings: graphics::Settings,
    errors: Arc<AtomicUsize>,
    blitter: wgpu::util::TextureBlitter,
}

fn fail(error: impl std::fmt::Display) -> graphics::Error {
    graphics::Error::GraphicsAdapterNotFound {
        backend: "wgpu",
        reason: graphics::error::Reason::RequestFailed(error.to_string()),
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        _: impl compositor::Display,
        compatible_window: impl compositor::Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        if backend.is_some_and(|name| name != "wgpu") {
            return Err(fail("exDesktop requires a hardware wgpu renderer"));
        }

        let instance = instance();
        let surface = instance.create_surface(compatible_window).map_err(fail)?;
        let adapter = adapter(&instance, Some(&surface)).await.map_err(fail)?;
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| capabilities.formats.first().copied())
            .ok_or_else(|| fail("surface has no color format"))?;
        let (device, queue, errors) = device(&adapter).await.map_err(fail)?;
        let blitter = wgpu::util::TextureBlitter::new(&device, format);
        let engine = Engine::new(
            &adapter,
            device.clone(),
            queue.clone(),
            format,
            settings.antialiasing,
            shell,
        );
        print_adapter("window", &adapter.get_info());
        Ok(Self {
            instance,
            adapter,
            format,
            device,
            queue,
            engine,
            settings,
            errors,
            blitter,
        })
    }

    fn create_renderer(&self) -> Renderer {
        Renderer {
            inner: iced_wgpu::Renderer::new(
                self.engine.clone(),
                self.settings.default_font,
                self.settings.default_text_size,
            ),
            glass: false,
        }
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Surface {
        let native = self
            .instance
            .create_surface(window)
            .expect("validated native window surface");
        let copy_source = native
            .get_capabilities(&self.adapter)
            .usages
            .contains(TextureUsages::COPY_SRC);
        let mut surface = Surface {
            native,
            copy_source,
            scene: None,
        };
        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }
        surface
    }

    fn configure_surface(&mut self, surface: &mut Surface, width: u32, height: u32) {
        let mut usage = TextureUsages::RENDER_ATTACHMENT;
        if surface.copy_source {
            usage |= TextureUsages::COPY_SRC;
        }
        surface.scene = None;
        surface.native.configure(
            &self.device,
            &wgpu::SurfaceConfiguration {
                usage,
                format: self.format,
                width,
                height,
                present_mode: wgpu::PresentMode::Fifo,
                alpha_mode: wgpu::CompositeAlphaMode::Auto,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            },
        );
    }

    fn information(&self) -> compositor::Information {
        let gpu = self.adapter.get_info();
        compositor::Information {
            adapter: gpu.name,
            backend: format!("{:?}", gpu.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Renderer,
        surface: &mut Surface,
        viewport: &Viewport,
        background: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let frame = surface
            .native
            .get_current_texture()
            .map_err(|error| match error {
                wgpu::SurfaceError::Timeout => compositor::SurfaceError::Timeout,
                wgpu::SurfaceError::Outdated => compositor::SurfaceError::Outdated,
                wgpu::SurfaceError::Lost => compositor::SurfaceError::Lost,
                wgpu::SurfaceError::OutOfMemory => compositor::SurfaceError::OutOfMemory,
                wgpu::SurfaceError::Other => compositor::SurfaceError::Other,
            })?;
        let target = frame.texture.create_view(&Default::default());
        let (width, height) = (viewport.physical_width(), viewport.physical_height());
        if renderer.glass && !surface.copy_source {
            let scene = surface.scene.get_or_insert_with(|| {
                super::kawase::texture(
                    &self.device,
                    "copyable window color",
                    (width, height),
                    self.format,
                    TextureUsages::COPY_SRC
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::RENDER_ATTACHMENT,
                )
                .create_view(&Default::default())
            });
            renderer
                .inner
                .present(Some(background), self.format, scene, viewport);
            let mut encoder = self.device.create_command_encoder(&Default::default());
            self.blitter
                .copy(&self.device, &mut encoder, scene, &target);
            self.queue.submit([encoder.finish()]);
        } else {
            surface.scene = None;
            renderer
                .inner
                .present(Some(background), self.format, &target, viewport);
        }
        super::media::complete_video_frame(&self.queue);
        on_pre_present();
        frame.present();
        if let Some(start) = STARTUP.take() {
            println!(
                "window_first_present elapsed_ms={:.3} size={width}x{height}",
                start.elapsed().as_secs_f64() * 1000.
            );
        }
        METRICS.with_borrow_mut(|metrics| {
            if metrics.len() == 2048 {
                metrics.clear();
            }
            let info = FrameInfo {
                at: Instant::now(),
                blur: renderer.glass,
                width,
                height,
                scale: viewport.scale_factor(),
                errors: self.errors.load(Ordering::Relaxed),
            };
            LAST.replace(Some(info.clone()));
            metrics.push(info);
        });
        Ok(())
    }

    fn screenshot(
        &mut self,
        renderer: &mut Renderer,
        viewport: &Viewport,
        background: Color,
    ) -> Vec<u8> {
        renderer.inner.screenshot(viewport, background)
    }
}

impl advanced::renderer::Headless for Renderer {
    async fn new(font: Font, size: Pixels, backend: Option<&str>) -> Option<Self> {
        if backend.is_some_and(|name| name != "wgpu") {
            return None;
        }
        let instance = instance();
        let adapter = adapter(&instance, None).await.ok()?;
        let (device, queue, _) = device(&adapter).await.ok()?;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let engine = Engine::new(&adapter, device, queue, format, None, Shell::headless());
        Some(Self {
            inner: iced_wgpu::Renderer::new(engine, font, size),
            glass: false,
        })
    }
    fn name(&self) -> String {
        "wgpu".into()
    }
    fn screenshot(&mut self, size: iced::Size<u32>, scale: f32, background: Color) -> Vec<u8> {
        self.inner
            .screenshot(&Viewport::with_physical_size(size, scale), background)
    }
}
