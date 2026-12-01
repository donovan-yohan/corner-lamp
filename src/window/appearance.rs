use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

use super::Settings;
use crate::{scene, startup};

const HEADER: &str = "corner-lamp-appearance-v4";
const FILE_NAME: &str = "appearance-v4.txt";
const MAX_BYTES: usize = 512;
const QUIET: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(super) struct Appearance {
    path: Option<PathBuf>,
    pending: Option<(Instant, Settings)>,
    pub(super) error: Option<String>,
}

impl Appearance {
    pub(super) fn load(solar_configured: bool) -> (Self, Settings) {
        let path = startup::platform_directory().map(|dir| dir.join("Corner Lamp").join(FILE_NAME));
        Self::open(path, solar_configured)
    }

    pub(super) fn open(path: Option<PathBuf>, solar_configured: bool) -> (Self, Settings) {
        let mut store = Self {
            path,
            ..Self::default()
        };
        let settings = match store.read() {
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
        (store, settings)
    }

    fn read(&self) -> io::Result<Option<Settings>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        for name in [
            FILE_NAME,
            "appearance-v3.txt",
            "appearance-v2.txt",
            "appearance-v1.txt",
        ] {
            let file = match File::open(path.with_file_name(name)) {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err),
            };
            let mut data = String::new();
            file.take(MAX_BYTES as u64 + 1).read_to_string(&mut data)?;
            return decode(&data).map(Some);
        }
        Ok(None)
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

    pub(super) fn save(&mut self, settings: Settings) -> bool {
        self.error = self
            .write(settings)
            .err()
            .map(|err| format!("Could not save appearance: {err}"));
        if self.error.is_some() {
            return false;
        }
        self.pending = None;
        true
    }

    fn write(&self, settings: Settings) -> io::Result<()> {
        let path = self.path.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no user preference directory")
        })?;
        let [a, b, c, d] = settings.palette;
        let mut data = format!(
            "{HEADER}\n{a:06x},{b:06x},{c:06x},{d:06x}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            settings.follow_time,
            settings.intensity,
            settings.glow,
            settings.motion,
            settings.saturation,
            settings.glow_spread
        );
        for phase in scene::SolarPhase::ALL {
            let look = settings.solar_looks[phase];
            let [a, b, c, d] = look.colors;
            writeln!(data, "{a:06x},{b:06x},{c:06x},{d:06x},{}", look.brightness).unwrap();
        }
        startup::replace_preference(path, data.as_bytes())
    }
}

fn colors<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<[u32; 4]> {
    let mut palette = [0; 4];
    for color in &mut palette {
        let hex = fields.next()?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *color = u32::from_str_radix(hex, 16).ok()?;
    }
    Some(palette)
}

fn decode(data: &str) -> io::Result<Settings> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid saved appearance");
    let mut lines = data.lines();
    if data.len() > MAX_BYTES {
        return Err(invalid());
    }
    let version = match lines.next() {
        Some(HEADER) => 4,
        Some("corner-lamp-appearance-v3") => 3,
        Some("corner-lamp-appearance-v2") => 2,
        Some("corner-lamp-appearance-v1") => 1,
        _ => return Err(invalid()),
    };
    let mut fields = lines.next().ok_or_else(invalid)?.split(',');
    let palette = colors(&mut fields).ok_or_else(invalid)?;
    if fields.next().is_some() {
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
    let glow = slider(0.0..=scene::MAX_GLOW)?;
    let motion = slider(0.0..=1.5)?;
    let saturation = if version == 1 {
        scene::DEFAULT_SATURATION
    } else {
        slider(scene::DEFAULT_SATURATION..=scene::MAX_SATURATION)?
    };
    let glow_spread = if version >= 3 {
        slider(scene::MIN_GLOW_SPREAD..=scene::MAX_GLOW_SPREAD)?
    } else {
        scene::DEFAULT_GLOW_SPREAD
    };
    let mut solar_looks = scene::SolarLooks::default();
    if version == 4 {
        for phase in scene::SolarPhase::ALL {
            let mut fields = lines.next().ok_or_else(invalid)?.split(',');
            let colors = colors(&mut fields).ok_or_else(invalid)?;
            let brightness = fields
                .next()
                .and_then(|s| s.parse().ok())
                .filter(|b| {
                    (scene::SolarLook::MIN_BRIGHTNESS..=scene::SolarLook::MAX_BRIGHTNESS)
                        .contains(b)
                })
                .ok_or_else(invalid)?;
            if fields.next().is_some() {
                return Err(invalid());
            }
            solar_looks[phase] = scene::SolarLook { colors, brightness };
        }
    }
    if lines.next().is_some() {
        return Err(invalid());
    }
    Ok(Settings {
        palette,
        solar_looks,
        follow_time,
        intensity,
        saturation,
        glow,
        glow_spread,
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
        let path = Some(dir.0.join(FILE_NAME));
        let placement = dir.0.join("startup-v1.txt");
        let solar = dir.0.join("solar-location.txt");
        fs::write(&placement, "corner-lamp-startup-v1\nwindowed\nfeed=on\n").unwrap();
        fs::write(&solar, "43.65,-79.38\n").unwrap();
        let location = crate::solar::Location::read(&solar).unwrap().is_some();
        let open = || Appearance::open(path.clone(), location);
        let (mut store, first) = open();
        assert!(first.follow_time);
        assert_eq!(first.glow_spread, 2.5);
        assert_eq!(
            first.glow,
            if cfg!(target_os = "windows") {
                2.75
            } else {
                1.12
            }
        );
        let legacy_path = dir.0.join("appearance-v1.txt");
        let legacy =
            "corner-lamp-appearance-v1\n18ab77,293450,e7fcba,010203\nfalse\n0.77\n1.14\n0\n";
        fs::write(&legacy_path, legacy).unwrap();
        let manual = Settings {
            palette: [0x18ab77, 0x293450, 0xe7fcba, 0x010203],
            solar_looks: scene::SolarLooks::default(),
            follow_time: false,
            intensity: 0.77,
            saturation: 1.6,
            glow: 1.14,
            glow_spread: 2.5,
            motion: 0.0,
        };
        assert!(
            open().1
                == Settings {
                    saturation: 1.0,
                    ..manual
                }
        );
        let v2_path = dir.0.join("appearance-v2.txt");
        let v2 =
            "corner-lamp-appearance-v2\n18ab77,293450,e7fcba,010203\nfalse\n0.77\n1.14\n0\n1.6\n";
        fs::write(&v2_path, v2).unwrap();
        assert!(open().1 == manual);
        let v3_path = dir.0.join("appearance-v3.txt");
        let v3 = "corner-lamp-appearance-v3\n18ab77,293450,e7fcba,010203\nfalse\n0.77\n1.14\n0\n1.6\n2.9\n";
        fs::write(&v3_path, v3).unwrap();
        assert!(
            open().1
                == Settings {
                    glow_spread: 2.9,
                    ..manual
                }
        );
        let now = Instant::now();
        store.edited(manual, now);
        assert_eq!(store.tick(now), Some(QUIET));
        assert!(!path.as_ref().unwrap().exists());
        assert_eq!(store.tick(now + QUIET), None);
        assert!(store.error.is_none() && open().1 == manual);
        let mut follow = Settings {
            follow_time: true,
            glow: 4.5,
            glow_spread: 3.0,
            motion: 1.34,
            ..manual
        };
        store.edited(follow, now);
        store.flush(); // normal exit before the edit settles
        assert!(store.error.is_none() && open().1 == follow);
        follow.solar_looks[scene::SolarPhase::Sunset] = scene::SolarLook {
            colors: [0x173aff, 0x00ce48, 0xf09857, 0x262b43],
            brightness: 0.73,
        };
        assert!(store.save(follow));
        assert!(open().1 == follow);
        assert_eq!(
            fs::read_to_string(placement).unwrap(),
            "corner-lamp-startup-v1\nwindowed\nfeed=on\n"
        );
        assert_eq!(fs::read_to_string(solar).unwrap(), "43.65,-79.38\n");
        assert_eq!(fs::read_to_string(legacy_path).unwrap(), legacy);
        assert_eq!(fs::read_to_string(v2_path).unwrap(), v2);
        assert_eq!(fs::read_to_string(v3_path).unwrap(), v3);
    }

    #[test]
    fn refuse_nonfinite_out_of_range_and_partial_appearance() {
        for suffix in [
            "true\nNaN\n0.8\n1.0\n1.2\n2.5\n",
            "true\n0.8\nNaN\n1.0\n1.2\n2.5\n",
            "true\n0.8\n4.51\n1.0\n1.2\n2.5\n",
            "true\n0.8\n0.8\n1.6\n1.2\n2.5\n",
            "true\n0.8\n0.8\n1.0\n1.81\n2.5\n",
            "true\n0.8\n0.8\n1.0\n1.2\n3.01\n",
            "true\n0.8\n0.8\n1.0\n1.2\nNaN\n",
            "true\n0.8\n0.8\n1.0\n1.2\n",
            "false\n0.8\n",
        ] {
            assert!(
                decode(&format!(
                    "corner-lamp-appearance-v3\n000000,000000,000000,000000\n{suffix}"
                ))
                .is_err()
            );
        }
        let valid = format!(
            "{HEADER}\n000000,000000,000000,000000\ntrue\n0.8\n0.8\n1.0\n1.2\n2.5\n{}",
            "ffffff,000000,bbbbbb,aaaaaa,0.8\n".repeat(4)
        );
        assert!(decode(&valid).is_ok());
        for bad in [
            valid.replacen(",0.8\n", ",NaN\n", 1),
            valid.replacen(",0.8\n", ",1.01\n", 1),
            valid.replacen("ffffff,", "+fffff,", 1),
            valid.replacen("ffffff,000000,bbbbbb,aaaaaa,0.8\n", "", 1),
        ] {
            assert!(decode(&bad).is_err());
        }
    }
}
