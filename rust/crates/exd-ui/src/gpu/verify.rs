//! Exercise the exact window blur pipeline with a deterministic offscreen input.
use std::sync::{atomic::Ordering, mpsc};

use iced::Rectangle;
use iced_wgpu::primitive::Pipeline;
use wgpu::*;

use super::{
    GpuError, READBACK_TIMEOUT, adapter, device, instance,
    kawase::{Kawase, texture},
    print_adapter,
};

const SIDE: u32 = 128;
const STRIDE: u32 = SIDE * 4;

/// Request a real hardware device and verify the GPU blur output using a readback.
pub async fn check_gpu() -> Result<(), GpuError> {
    let instance = instance();
    let adapter = adapter(&instance, None).await?;
    print_adapter("check-gpu", &adapter.get_info());
    let (device, queue, errors) = device(&adapter).await?;
    device.push_error_scope(ErrorFilter::Validation);
    let format = TextureFormat::Rgba8Unorm;
    let target = texture(
        &device,
        "verification target",
        (SIDE, SIDE),
        format,
        TextureUsages::COPY_DST | TextureUsages::COPY_SRC | TextureUsages::RENDER_ATTACHMENT,
    );
    let view = target.create_view(&Default::default());
    let mut pixels = Vec::with_capacity((SIDE * STRIDE) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let tone = if (x / 10 + y / 10) % 2 == 0 { 20 } else { 235 };
            pixels.extend([tone, tone, tone, 255]);
        }
    }
    let layout = TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(STRIDE),
        rows_per_image: Some(SIDE),
    };
    queue.write_texture(target.as_image_copy(), &pixels, layout, target.size());
    let bounds = Rectangle {
        x: 16u32,
        y: 16u32,
        width: 96u32,
        height: 96u32,
    };
    let mut blur = Kawase::new(&device, &queue, format);
    blur.prepare_panel(0, bounds, 17., [0.56, 0.36, 0.52, 1.], 0.2, (SIDE, SIDE));
    let mut encoder = device.create_command_encoder(&Default::default());
    blur.render_panel(0, &mut encoder, &view, bounds);
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("offscreen readback"),
        size: u64::from(SIDE * STRIDE),
        mapped_at_creation: false,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout,
        },
        target.size(),
    );
    let submission = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::sync_channel(1);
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
    if let Some(error) = device.pop_error_scope().await {
        return Err(GpuError::Verify(error.to_string()));
    }
    let output = slice.get_mapped_range();
    let var_in = variance(&pixels);
    let var_out = variance(&output);
    let corner = ((bounds.x + bounds.y * SIDE) * 4) as usize;
    if var_out >= var_in * 0.5
        || var_out <= 0.1
        || output[..4] != pixels[..4]
        || output[corner..corner + 4] != pixels[corner..corner + 4]
    {
        return Err(GpuError::Verify(format!(
            "unexpected blur or rounded mask variance {var_in:.3} -> {var_out:.3}"
        )));
    }
    let error_count = errors.load(Ordering::Relaxed);
    if error_count != 0 {
        return Err(GpuError::Verify(format!("{error_count} validation errors")));
    }
    println!("Dual-Kawase Downsample Pass executed");
    println!("Dual-Kawase Upsample Pass executed with rounded mask and tint");
    println!(
        "blur pixels=128x128 input_variance={var_in:.3} output_variance={var_out:.3} corners_preserved=true validation_errors={error_count}"
    );
    Ok(())
}

fn variance(pixels: &[u8]) -> f64 {
    let (mut sum, mut squares, mut count) = (0., 0., 0.);
    for y in 28..100 {
        for x in 28..100 {
            let value = f64::from(pixels[((x + y * SIDE) * 4) as usize]);
            sum += value;
            squares += value * value;
            count += 1.;
        }
    }
    squares / count - (sum / count).powi(2)
}
