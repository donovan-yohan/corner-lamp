use std::{fs, io::BufReader, path::PathBuf, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn solar_preview_uses_absolute_wall_time_at_the_same_pose() {
    let dir = std::env::temp_dir().join(format!("corner-lamp-solar-cli-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let temp = Scratch(dir);
    let run = |file: &str, args: &[&str]| {
        let path = temp.0.join(file);
        let output = Command::new(env!("CARGO_BIN_EXE_corner-lamp"))
            .arg("--preview")
            .arg(&path)
            .args(["--size", "96x360", "--time", "10"])
            .args(args)
            .output()
            .unwrap();
        (path, output)
    };
    let render = |file, at| {
        let (path, output) = run(
            file,
            &["--solar-location", "51.5081,-0.1248", "--solar-at", at],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("Solar events (Unix UTC seconds)")
        );
        let decoder = png::Decoder::new(BufReader::new(fs::File::open(path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let image = reader.next_frame(&mut pixels).unwrap();
        assert_eq!(
            (image.width, image.height, image.color_type),
            (96, 360, png::ColorType::Rgb)
        );
        pixels
    };
    let night = render("night.png", "2026-06-29T01:00:00Z");
    let dawn = render("dawn.png", "2026-06-29T03:45:17Z");
    let day = render("day.png", "2026-06-29T12:00:00Z");
    let dusk = render("dusk.png", "2026-06-29T20:21:00Z");
    let dusk_same = render("dusk-offset.png", "2026-06-29T21:21:00+01:00");
    assert_eq!(dusk, dusk_same);
    assert_ne!(night, day);
    assert_ne!(day, dusk);
    let paint = |rgb: &[u8], x: usize, y: usize| {
        let i = (y * 96 + x) * 3;
        [rgb[i], rgb[i + 1], rgb[i + 2]].map(i16::from)
    };
    let [r, g, b] = paint(&night, 48, 354);
    assert!(g > r + 48 && b > r + 48, "night wax is cyan below");
    let [r, g, b] = paint(&night, 48, 5);
    assert!(b > r.max(g) + 64, "night wax is deep blue above");
    let [r, g, b] = paint(&night, 8, 280);
    assert!(
        b > g + 12 && r > g + 8,
        "night glass remains violet away from wax: {r} {g} {b}"
    );
    let [r, g, b] = paint(&dawn, 8, 280);
    assert!(r > b + 15 && b > g + 15, "sunrise glass stays rose-pink");
    let [_, g, b] = paint(&day, 48, 354);
    assert!(g > b + 24, "day wax is yellow-green below");
    let [r, g, _] = paint(&day, 48, 5);
    assert!(g > r + 55, "day wax is jade above");
    let [r, g, b] = paint(&day, 8, 280);
    assert!(
        (r - g).abs() < 18 && r.min(g) > b + 32 && r.max(g) < 150,
        "day glass remains dark yellow: {r} {g} {b}"
    );
    let [r, g, b] = paint(&dusk, 8, 295);
    assert!(
        r > g + 30 && g > b && r < 160,
        "sunset glass remains dark red-orange"
    );

    for args in [
        &["--solar-location", "51.5,0"][..],
        &["--solar-at", "2026-06-29T12:00:00Z"][..],
        &[
            "--solar-location",
            "51.5,0",
            "--solar-at",
            "2026-06-29T12:00:00",
        ][..],
        &[
            "--solar-location",
            "51.5,0",
            "--solar-at",
            "2026-06-29T12:00:00Z",
            "--preset",
            "amber",
        ][..],
    ] {
        let (path, output) = run("refused.png", args);
        assert!(!output.status.success() && !path.exists());
    }
}
