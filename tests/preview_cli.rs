use std::{fs, io::BufReader, path::PathBuf, process::Command};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("corner-lamp-preview-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn preview_repeats_a_known_pose_and_tracks_the_chosen_palette() {
    let temp = Scratch::new();
    let render = |file: &str, time: &str, preset: &str, options: &[&str]| {
        let path = temp.0.join(file);
        let output = Command::new(env!("CARGO_BIN_EXE_corner-lamp"))
            .arg("--preview")
            .arg(&path)
            .args(["--size", "96x360", "--time", time, "--preset", preset])
            .args(options)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let decoder = png::Decoder::new(BufReader::new(fs::File::open(path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(
            (info.width, info.height, info.color_type),
            (96, 360, png::ColorType::Rgb)
        );
        pixels
    };
    let amber = render("amber.png", "10", "amber", &[]);
    assert_eq!(amber, render("repeat.png", "10", "amber", &[]));
    assert_eq!(
        amber,
        render("neutral.png", "10", "amber", &["--saturation", "1.0"])
    );
    assert_ne!(
        amber,
        render("rich.png", "10", "amber", &["--saturation", "1.5"])
    );
    assert!(
        amber != render("drift.png", "12", "amber", &[]),
        "wax did not advance between the preview times"
    );
    let citron = render("citron.png", "10", "citron", &[]);
    let base = (359 * 96 + 48) * 3;
    assert!(
        citron[base + 2] > amber[base + 2] + 30,
        "citron changes the visible wax"
    );
    for value in ["NaN", "0.99", "1.81"] {
        let path = temp.0.join("invalid-saturation.png");
        let output = Command::new(env!("CARGO_BIN_EXE_corner-lamp"))
            .arg("--preview")
            .arg(&path)
            .args(["--saturation", value])
            .output()
            .unwrap();
        assert!(!output.status.success() && !path.exists());
        assert!(String::from_utf8_lossy(&output.stderr).contains("preview saturation"));
    }
}
