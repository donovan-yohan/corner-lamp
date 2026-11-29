use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::Settings;
use crate::{scene, startup};

const HEADER: &str = "corner-lamp-appearance-v2";
const LEGACY_HEADER: &str = "corner-lamp-appearance-v1";
const MAX_BYTES: usize = 256;
const QUIET: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(super) struct Appearance {
    path: Option<PathBuf>,
    pending: Option<(Instant, Settings)>,
    pub(super) error: Option<String>,
}

impl Appearance {
    pub(super) fn load(solar_configured: bool, solar_override: bool) -> (Self, Settings) {
        let path = startup::platform_directory()
            .map(|dir| dir.join("Corner Lamp").join("appearance-v2.txt"));
        Self::open(path, solar_configured, solar_override)
    }

    fn open(
        path: Option<PathBuf>,
        solar_configured: bool,
        solar_override: bool,
    ) -> (Self, Settings) {
        let mut store = Self {
            path,
            ..Self::default()
        };
        let mut settings = match store.read() {
            Ok(Some(settings)) => settings,
            result => {
                store.error = result
                    .err()
                    .map(|err| format!("Could not read appearance: {err}"));
                Settings {
                    follow_time: solar_configured,
                    ..Settings::default()
                }
            }
        };
        // A launch-only flag never rewrites a saved manual mode by itself.
        settings.follow_time |= solar_override;
        (store, settings)
    }

    fn read(&self) -> io::Result<Option<Settings>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                match File::open(path.with_file_name("appearance-v1.txt")) {
                    Ok(file) => file,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(err) => return Err(err),
                }
            }
            Err(err) => return Err(err),
        };
        let mut data = String::new();
        file.take(MAX_BYTES as u64 + 1).read_to_string(&mut data)?;
        decode(&data).map(Some)
    }

    pub(super) fn edited(&mut self, settings: Settings, now: Instant) {
        self.pending = Some((now + QUIET, settings));
    }

    pub(super) fn tick(&mut self, now: Instant) -> Option<Duration> {
        let (due, _) = self.pending?;
        if due > now {
            return Some(due - now);
        }
        self.flush();
        None
    }

    pub(super) fn flush(&mut self) {
        if let Some((_, settings)) = self.pending.take() {
            self.error = self
                .write(settings)
                .err()
                .map(|err| format!("Could not save appearance: {err}"));
        }
    }

    fn write(&self, settings: Settings) -> io::Result<()> {
        let path = self.path.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no user preference directory")
        })?;
        let [a, b, c, d] = settings.palette;
        let data = format!(
            "{HEADER}\n{a:06x},{b:06x},{c:06x},{d:06x}\n{}\n{}\n{}\n{}\n{}\n",
            settings.follow_time,
            settings.intensity,
            settings.glow,
            settings.motion,
            settings.saturation
        );
        startup::replace_preference(path, data.as_bytes())
    }
}

fn decode(data: &str) -> io::Result<Settings> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid saved appearance");
    let mut lines = data.lines();
    if data.len() > MAX_BYTES {
        return Err(invalid());
    }
    let legacy = match lines.next() {
        Some(HEADER) => false,
        Some(LEGACY_HEADER) => true,
        _ => return Err(invalid()),
    };
    let mut colors = lines.next().ok_or_else(invalid)?.split(',');
    let mut palette = [0; 4];
    for color in &mut palette {
        let hex = colors
            .next()
            .filter(|hex| hex.len() == 6)
            .ok_or_else(invalid)?;
        *color = u32::from_str_radix(hex, 16).map_err(|_| invalid())?;
    }
    if colors.next().is_some() {
        return Err(invalid());
    }
    let follow_time = lines
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)?;
    let mut slider = |range: std::ops::RangeInclusive<f32>| {
        lines
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|v| range.contains(v))
            .ok_or_else(invalid)
    };
    let intensity = slider(0.2..=1.0)?;
    let glow = slider(0.0..=1.5)?;
    let motion = slider(0.0..=1.5)?;
    let saturation = if legacy {
        scene::DEFAULT_SATURATION
    } else {
        slider(scene::DEFAULT_SATURATION..=scene::MAX_SATURATION)?
    };
    if lines.next().is_some() {
        return Err(invalid());
    }
    Ok(Settings {
        palette,
        follow_time,
        intensity,
        saturation,
        glow,
        motion,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn edits_restore_after_reopen_without_rewriting_boot_or_solar() {
        let dir =
            std::env::temp_dir().join(format!("corner-lamp-appearance-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let dir = Cleanup(dir);
        let path = Some(dir.0.join("appearance-v2.txt"));
        let placement = dir.0.join("startup-v1.txt");
        let solar = dir.0.join("solar-location.txt");
        fs::write(&placement, "corner-lamp-startup-v1\nwindowed\nfeed=on\n").unwrap();
        fs::write(&solar, "43.65,-79.38\n").unwrap();
        let location = crate::solar::Location::read(&solar).unwrap().is_some();
        let open = |override_solar| Appearance::open(path.clone(), location, override_solar);
        let (mut store, first) = open(false);
        assert!(first.follow_time);
        let legacy_path = dir.0.join("appearance-v1.txt");
        let legacy =
            "corner-lamp-appearance-v1\n18ab77,293450,e7fcba,010203\nfalse\n0.77\n1.14\n0\n";
        fs::write(&legacy_path, legacy).unwrap();
        let manual = Settings {
            palette: [0x18ab77, 0x293450, 0xe7fcba, 0x010203],
            follow_time: false,
            intensity: 0.77,
            saturation: 1.6,
            glow: 1.14,
            motion: 0.0,
        };
        assert!(
            open(false).1
                == Settings {
                    saturation: 1.0,
                    ..manual
                }
        );
        let now = Instant::now();
        store.edited(manual, now);
        assert_eq!(store.tick(now), Some(QUIET));
        assert!(!path.as_ref().unwrap().exists());
        assert_eq!(store.tick(now + QUIET), None);
        assert!(store.error.is_none() && open(false).1 == manual);
        assert!(open(true).1.follow_time);
        assert!(open(false).1 == manual);
        let follow = Settings {
            follow_time: true,
            motion: 1.34,
            ..manual
        };
        store.edited(follow, now);
        store.flush(); // normal exit before the edit settles
        assert!(store.error.is_none() && open(false).1 == follow);
        assert_eq!(
            fs::read_to_string(placement).unwrap(),
            "corner-lamp-startup-v1\nwindowed\nfeed=on\n"
        );
        assert_eq!(fs::read_to_string(solar).unwrap(), "43.65,-79.38\n");
        assert_eq!(fs::read_to_string(legacy_path).unwrap(), legacy);
    }

    #[test]
    fn refuse_nonfinite_out_of_range_and_partial_appearance() {
        for suffix in [
            "true\nNaN\n0.8\n1.0\n1.2\n",
            "true\n0.8\n0.8\n1.6\n1.2\n",
            "true\n0.8\n0.8\n1.0\n1.81\n",
            "false\n0.8\n",
        ] {
            assert!(decode(&format!("{HEADER}\n000000,000000,000000,000000\n{suffix}")).is_err());
        }
    }
}
