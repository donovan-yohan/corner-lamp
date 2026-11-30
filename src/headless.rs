use std::{fs::OpenOptions, io::BufWriter, path::Path};

use crate::{
    Result, feed,
    gpu::{self, FeedCapture, Gpu, Readback},
    scene::{
        Canvas, DEFAULT_GLOW, DEFAULT_INTENSITY, PRESETS, Preset, START_TIME, Uniforms, colors,
        solar_palette,
    },
    solar::SolarDay,
    test_timer::Timer,
};

pub fn feed_test(port: u16) -> Result<()> {
    if port == feed::LIVE_PORT {
        return Err(format!(
            "port {port} is reserved for live lamp output; use an isolated test port"
        )
        .into());
    }
    let mut publisher = feed::Publisher::new(port)?;
    let gpu = headless_gpu()?;
    let timer = Timer::new()?;
    // Use a half-resolution portrait target, as in the native window.
    let size = [128, 480];
    let canvas = Canvas::new(size, size.map(|n| n as f32 * 2.0));
    let base = gpu.new_base(size);
    let mut capture = FeedCapture::new(&gpu, feed::SIZE)?;
    let mut sent = 0;
    for i in 0..20 {
        let time = START_TIME + f64::from(i) / 10.0;
        let uniforms = default_uniforms(canvas, time, PRESETS[0]);
        let mut encoder = gpu.encoder();
        gpu.draw_lamp(&mut encoder, &base, &uniforms);
        capture.encode(&mut encoder, &base);
        let submission = gpu.queue.submit([encoder.finish()]);
        capture.readback.begin();
        let rgb = capture.readback.wait_rgb(&gpu.device, submission)?;
        loop {
            let delay = publisher.delay();
            if delay.is_zero() {
                break;
            }
            timer.wait(delay)?;
        }
        sent += usize::from(publisher.publish(&rgb, capture.source_extent)?);
    }
    println!(
        "{} ({:?}): sent {sent}/20 rendered {}×{} frames to 127.0.0.1:{port}",
        gpu.info.name,
        gpu.info.backend,
        feed::SIZE[0],
        feed::SIZE[1]
    );
    Ok(())
}

pub enum PreviewLook {
    Preset(Preset),
    Solar(SolarDay, f64),
}

pub fn preview(
    path: &Path,
    size: [u32; 2],
    time: f64,
    look: PreviewLook,
    saturation: f32,
) -> Result<()> {
    let gpu = headless_gpu()?;
    let canvas = Canvas::new(size, size.map(|n| n as f32));
    let base = gpu.new_base(size);
    let mut staging = Readback::new(&gpu.device, size);
    let mut encoder = gpu.encoder();
    let (uniforms, title) = match look {
        PreviewLook::Preset(preset) => (default_uniforms(canvas, time, preset), preset.title),
        PreviewLook::Solar(day, at) => {
            println!(
                "Solar events (Unix UTC seconds): sunrise {:.0}, sunset {:.0}",
                day.rise, day.set
            );
            let (palette, intensity) = solar_palette(day, at, DEFAULT_INTENSITY);
            (
                Uniforms::new(canvas, time, palette, intensity, DEFAULT_GLOW).with_solar_glass(),
                "Solar palette",
            )
        }
    };
    gpu.draw_lamp(&mut encoder, &base, &uniforms.with_saturation(saturation));
    staging.copy(&mut encoder, &base.target);
    let submission = gpu.queue.submit([encoder.finish()]);
    staging.begin();
    let rgb = staging.wait_rgb(&gpu.device, submission)?;
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut png = png::Encoder::new(BufWriter::new(file), size[0], size[1]);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut png = png.write_header()?;
    png.write_image_data(&rgb)?;
    png.finish()?;
    println!(
        "{} ({:?}): wrote {}×{} {} t={time} to {}",
        gpu.info.name,
        gpu.info.backend,
        size[0],
        size[1],
        title,
        path.display()
    );
    Ok(())
}

fn headless_gpu() -> Result<Gpu> {
    let instance = gpu::instance();
    Gpu::new(&Gpu::adapter(&instance, None)?)
}

fn default_uniforms(canvas: Canvas, time: f64, preset: Preset) -> Uniforms {
    Uniforms::new(
        canvas,
        time,
        colors(preset.colors),
        DEFAULT_INTENSITY,
        DEFAULT_GLOW,
    )
}
