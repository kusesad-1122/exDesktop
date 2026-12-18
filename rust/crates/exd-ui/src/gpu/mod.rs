//! Required hardware renderer and the Dual Kawase blur passes.
mod compositor;
mod kawase;
pub(crate) mod media;
mod verify;

pub use compositor::mark_startup;
pub(crate) use compositor::{Renderer, frame_info, take_metrics};
pub(crate) use kawase::Glass;
pub use media::check_frame as check_media_frame;
pub use verify::check_gpu;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use thiserror::Error;
use wgpu::{
    Adapter, AdapterInfo, Backend, Backends, Device, DeviceDescriptor, DeviceType, Instance,
    InstanceDescriptor, Queue,
};

#[derive(Debug, Error)]
/// A hardware renderer or pixel verification failure.
pub enum GpuError {
    /// wgpu could not acquire a compatible hardware adapter.
    #[error("no compatible hardware adapter: {0}")]
    Adapter(String),
    /// The requested backend is required, and the adapter used another backend.
    #[error("required hardware backend unavailable: {0}")]
    Backend(String),
    /// Creating the GPU device failed.
    #[error("GPU device request failed: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    /// Pixel readback or a validation check failed.
    #[error("GPU verification failed: {0}")]
    Verify(String),
}

fn instance() -> Instance {
    Instance::new(&InstanceDescriptor {
        backends: if cfg!(target_os = "macos") {
            Backends::METAL
        } else {
            Backends::VULKAN | Backends::DX12
        },
        // Keep wgpu validation enabled in Release as well.
        flags: wgpu::InstanceFlags::VALIDATION,
        ..Default::default()
    })
}

async fn adapter(
    instance: &Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<Adapter, GpuError> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
        })
        .await
        .map_err(|err| GpuError::Adapter(err.to_string()))?;
    let info = adapter.get_info();
    if info.device_type == DeviceType::Cpu
        || (cfg!(target_os = "macos") && info.backend != Backend::Metal)
    {
        return Err(GpuError::Backend(format!(
            "{:?} {}",
            info.backend, info.name
        )));
    }
    Ok(adapter)
}

async fn device(adapter: &Adapter) -> Result<(Device, Queue, Arc<AtomicUsize>), GpuError> {
    let (device, queue) = adapter
        .request_device(&DeviceDescriptor {
            label: Some("exDesktop GPU"),
            memory_hints: wgpu::MemoryHints::Performance,
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        })
        .await?;
    let errors = Arc::new(AtomicUsize::new(0));
    let callback = errors.clone();
    device.on_uncaptured_error(Arc::new(move |error| {
        callback.fetch_add(1, Ordering::Relaxed);
        eprintln!("wgpu validation error: {error}");
    }));
    Ok((device, queue, errors))
}

fn print_adapter(label: &str, info: &AdapterInfo) {
    println!(
        "{label} backend={:?} adapter={:?} vendor=0x{:04x} device=0x{:04x} type={:?}",
        info.backend, info.name, info.vendor, info.device, info.device_type
    );
}

const READBACK_TIMEOUT: Duration = Duration::from_secs(8);
