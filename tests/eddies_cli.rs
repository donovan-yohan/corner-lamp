use std::{env, fs, io::BufReader, path::PathBuf, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Count bright connected forms in the shipped Citron rendering. Exclude both
// reservoirs, require sustained painted area, and ignore little air arcs.
fn detached_bodies(path: PathBuf) -> usize {
    let decoder = png::Decoder::new(BufReader::new(fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    assert_eq!([info.width, info.height], [682, 2560]);
    assert_eq!(info.color_type, png::ColorType::Rgb);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let (w, h) = (341, 1280);
    let mut wax: Vec<_> = bytes[..info.buffer_size()]
        .chunks_exact(w * 2 * 3)
        .step_by(2)
        .flat_map(|row| row.chunks_exact(3).step_by(2))
        .map(|rgb| rgb[0] >= 171 && rgb[1] >= 190)
        .collect();
    assert_eq!(wax.len(), w * h);
    let mut detached = 0;
    let mut pending = Vec::new();
    for start in 0..wax.len() {
        if !std::mem::replace(&mut wax[start], false) {
            continue;
        }
        pending.push(start);
        let (mut area, mut min_y, mut max_y) = (0, h, 0);
        while let Some(index) = pending.pop() {
            let (x, y) = (index % w, index / w);
            area += 1;
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            for next in [
                (x > 0).then(|| index - 1),
                (x + 1 < w).then(|| index + 1),
                (y > 0).then(|| index - w),
                (y + 1 < h).then(|| index + w),
            ]
            .into_iter()
            .flatten()
            {
                if std::mem::replace(&mut wax[next], false) {
                    pending.push(next);
                }
            }
        }
        detached += usize::from(area >= 7500 && min_y > 2 && max_y < h - 4);
    }
    detached
}

#[test]
fn three_separate_wax_bodies_appear_in_multiple_portrait_poses() {
    let scratch =
        Scratch(env::temp_dir().join(format!("corner-lamp-eddies-{}", std::process::id())));
    fs::create_dir(&scratch.0).unwrap();
    let renderer = env::var_os("CORNER_LAMP_TEST_EXE")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_corner-lamp").into());
    // Sample a full two minutes of circulation at a regular cadence after
    // startup. Extra time attached shifts detached flight across cycles.
    let poses: Vec<_> = (16..=120).step_by(4).map(|time| time.to_string()).collect();
    let counts: Vec<_> = poses
        .iter()
        .map(|time| {
            let path = scratch.0.join(format!("pose-{time}.png"));
            let output = Command::new(&renderer)
                .arg("--preview")
                .arg(&path)
                .args(["--size", "682x2560", "--time", time, "--preset", "citron"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            detached_bodies(path)
        })
        .collect();
    eprintln!("detached bodies at {poses:?}: {counts:?}");
    assert!(
        counts.iter().filter(|&&bodies| bodies >= 3).count() >= 3,
        "detached bodies at {poses:?}: {counts:?}"
    );
}
