use std::{
    env, fs,
    io::BufReader,
    path::{Path, PathBuf},
    process::Command,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("corner-lamp-canvas-resize-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Rgb = [u8; 3];

fn preview(dir: &Path, width: usize, height: usize, time: &str) -> Vec<Rgb> {
    let size = format!("{width}x{height}");
    let path = dir.join(format!("amber-{size}-{time}.png"));
    let renderer = env::var_os("CORNER_LAMP_TEST_EXE")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_corner-lamp").into());
    let output = Command::new(renderer)
        .arg("--preview")
        .arg(&path)
        .args(["--size", &size, "--time", time, "--preset", "amber"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "preview {size} at {time}s: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let decoder = png::Decoder::new(BufReader::new(fs::File::open(&path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!(
        (
            info.width as usize,
            info.height as usize,
            info.color_type,
            info.bit_depth
        ),
        (width, height, png::ColorType::Rgb, png::BitDepth::Eight),
    );
    let (pixels, remainder) = pixels[..info.buffer_size()].as_chunks::<3>();
    assert!(remainder.is_empty());
    pixels.to_vec()
}

fn is_wax(rgb: Rgb) -> bool {
    // Bright red is a broad foreground cut in the amber preset, not an exact
    // palette match. Cuts of 180–210 pick nearly the same old-renderer contours.
    rgb[0] >= 195
}

fn assert_live_canvas(frames: &[Vec<Rgb>], w: usize, h: usize) {
    // The crown retains part of the circulating wax; it should contact the
    // edge without leaving the underlying target unused or drawing a cap.
    let top_band = (h / 100) * w;
    let top_crossings: Vec<_> = frames
        .iter()
        .map(|frame| frame[..top_band].iter().filter(|&&rgb| is_wax(rgb)).count())
        .collect();
    eprintln!("{w}x{h}: wax crosses the top by phase {top_crossings:?}/{top_band}");
    assert!(
        top_crossings
            .iter()
            .filter(|&&count| count * 20 >= top_band)
            .count()
            >= 2,
        "{w}x{h}: crown wax never meets the top crop"
    );
    for frame in frames {
        let floor = frame[(h - 1) * w..]
            .iter()
            .filter(|&&rgb| is_wax(rgb))
            .count();
        assert!(
            floor * 10 >= w * 9,
            "{w}x{h}: bottom edge lost the wax reservoir ({floor}/{w})"
        );
    }
    for (band, start, end) in [
        ("crown lobe", h / 16, 3 * h / 8),
        ("middle", 7 * h / 16, 9 * h / 16),
        ("base lobe", 5 * h / 8, 15 * h / 16),
    ] {
        let total = (end - start) * w;
        for frame in frames {
            let painted = frame[start * w..end * w]
                .iter()
                .filter(|rgb| rgb.iter().any(|&c| c > 12))
                .count();
            assert!(
                painted * 20 >= total * 19,
                "{w}x{h} {band}: blank canvas ({painted}/{total})"
            );
        }
        let moving: Vec<_> = frames
            .windows(2)
            .map(|pair| {
                pair[0][start * w..end * w]
                    .iter()
                    .zip(&pair[1][start * w..end * w])
                    .filter(|&(&a, &b)| is_wax(a) != is_wax(b) && a[0].abs_diff(b[0]) >= 16)
                    .count()
            })
            .collect();
        eprintln!("{w}x{h} {band}: wax motion by step {moving:?}/{total}");
        assert!(
            moving.iter().filter(|&&n| n * 50 >= total).count() >= 4,
            "{w}x{h} {band}: inactive canvas through the cycle"
        );
    }
}

#[test]
fn taller_preview_adds_live_canvas_without_cropping_or_bars() {
    let dir = Scratch::new();
    let (w, short, tall) = (341, 640, 1280);
    // Sample launch and docking on both ends, not only scattered late poses.
    let phases = [
        "0", "3", "4.4", "5.3", "6.7", "8.6", "10", "11.1", "12", "14", "18", "22", "25", "33",
        "44", "55", "66",
    ];
    let frames = |h| phases.map(|t| preview(&dir.0, w, h, t));
    assert_live_canvas(&frames(short), w, short);
    assert_live_canvas(&frames(tall), w, tall);
    // The separate contour fixture measures one body in isolation; a largest
    // component heuristic across this complete scene could track a different one.
}
