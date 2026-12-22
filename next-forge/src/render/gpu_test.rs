//! No window, no Iced layout or text rasterizer. Actually send work to the GPU and read it back.
use super::*;

#[test]
#[ignore = "requires local display adapter"]
fn million_events_offscreen() -> anyhow::Result<()> {
    let instance = Instance::default();
    let adapter =
        iced::futures::executor::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
    let info = adapter.get_info();
    println!(
        "Adapter {} / {:?} / {:?}",
        info.name, info.backend, info.device_type
    );
    let (dev, queue) =
        iced::futures::executor::block_on(adapter.request_device(&DeviceDescriptor::default()))?;
    let format = TextureFormat::Rgba8UnormSrgb;
    let mut gpu = Gpu::create(&dev, format);
    let mut scene = Scene::default();
    for i in 0..1_000_000 {
        scene.push(i % 5, "", false);
    }
    let (width, height) = (1920, 300);
    let extent = Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let target = dev.create_texture(&TextureDescriptor {
        label: None,
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&TextureViewDescriptor::default());
    let readback = dev.create_buffer(&BufferDescriptor {
        label: None,
        size: (width * height * 4) as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let start = std::time::Instant::now();
    for frame in 0..100 {
        let fraction = if frame == 99 {
            1.
        } else {
            10f64.powf(-4.0 * frame as f64 / 100.)
        };
        let batch = scene.build(
            Camera {
                fraction,
                begin: (1. - fraction) * 0.5,
            },
            width as f32,
            height as f32,
            None,
        );
        gpu.upload(&dev, &queue, &batch);
        let mut enc = dev.create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let mut pass = enc.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::WHITE),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            gpu.draw_instances(&mut pass, batch.len() as u32);
        }
        if frame == 99 {
            enc.copy_texture_to_buffer(
                target.as_image_copy(),
                TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: None,
                    },
                },
                extent,
            );
        }
        queue.submit([enc.finish()]);
    }
    let slice = readback.slice(..);
    slice.map_async(MapMode::Read, |r| r.unwrap());
    dev.poll(PollType::wait_indefinitely())?;
    let pixels = slice.get_mapped_range();
    let mut counts = [0; 5];
    for (i, p) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if p[0].min(p[1]).min(p[2]) < 170 {
            counts[i / (width as usize * 60)] += 1;
        }
    }
    println!(
        "1M / 1920x300 / 100 frame submissions + readback: {:?}, dark pixels per lane: {counts:?}",
        start.elapsed()
    );
    assert!(counts.iter().all(|n| *n > 10000));
    Ok(())
}
