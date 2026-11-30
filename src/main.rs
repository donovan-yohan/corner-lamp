#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod feed;
mod flow;
#[cfg(test)]
mod flow_render_tests;
mod gpu;
mod headless;
#[cfg(test)]
mod optics_tests;
mod playback;
mod scene;
mod solar;
mod startup;
mod test_timer;
mod wax;
mod window;

use std::{env, path::Path, process::ExitCode};

use scene::{PRESETS, REFERENCE_SIZE, START_TIME};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const HELP: &str = "Corner Lamp — Eddies\n\
  corner-lamp [--feed] [--fullscreen [--display N]] [--solar-location LAT,LON]\n\
  corner-lamp [--feed] --windowed [--solar-location LAT,LON]\n\
  corner-lamp --playback <running|paused|off|status>  (Windows, live instance)\n\
  corner-lamp --feed-test <port>\n\
  corner-lamp --preview <new.png> [--size 341x1280] [--time 3] [--preset amber] [--saturation 1.0]\n\
  corner-lamp --preview <new.png> --solar-location LAT,LON --solar-at RFC3339 [--size 341x1280] [--time 3] [--saturation 1.0]\n\
Presets: amber, radio, jade, citron, dusk";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Corner Lamp: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            println!("{HELP}");
            Ok(())
        }
        [option, rest @ ..] if option == "--playback" => {
            let command = match rest {
                [value] => value.to_str().and_then(playback::Command::parse),
                _ => None,
            }
            .ok_or("--playback needs one of: running, paused, off, status")?;
            playback::send(command)
        }
        [option, port] if option == "--feed-test" => {
            let port = port
                .to_str()
                .and_then(|p| p.parse::<u16>().ok())
                .filter(|p| *p != 0)
                .ok_or("--feed-test needs a localhost port in 1..65535")?;
            headless::feed_test(port)
        }
        [option, path, options @ ..] if option == "--preview" => {
            let (mut size, mut time, mut preset) = (REFERENCE_SIZE, START_TIME, None);
            let (mut location, mut solar_at) = (None, None);
            let mut saturation = None;
            let (pairs, remainder) = options.as_chunks::<2>();
            if !remainder.is_empty() {
                return Err("preview options require a value (see --help)".into());
            }
            for pair in pairs {
                let value = pair[1].to_str().ok_or("preview option is not Unicode")?;
                match pair[0].to_str() {
                    Some("--size") => {
                        let (w, h) = value.split_once('x').ok_or("size must be WIDTHxHEIGHT")?;
                        size = [w.parse()?, h.parse()?];
                        if size.iter().any(|n| !(1..=2560).contains(n)) {
                            return Err("preview dimensions must each be in 1..2560".into());
                        }
                    }
                    Some("--time") => {
                        time = value.parse()?;
                        if !(0.0..=86_400.0).contains(&time) {
                            return Err(
                                "preview time must be finite and in 0..86400 seconds".into()
                            );
                        }
                    }
                    Some("--preset") => {
                        preset = Some(
                            *PRESETS
                                .iter()
                                .find(|p| p.key == value)
                                .ok_or("unknown preset (see --help)")?,
                        );
                    }
                    Some("--solar-location") if location.is_none() => {
                        location = Some(value.parse::<solar::Location>()?)
                    }
                    Some("--solar-at") if solar_at.is_none() => {
                        solar_at = Some(chrono::DateTime::parse_from_rfc3339(value)?)
                    }
                    Some("--saturation") if saturation.is_none() => {
                        saturation = Some(
                            value
                                .parse::<f32>()
                                .ok()
                                .filter(|v| {
                                    (scene::DEFAULT_SATURATION..=scene::MAX_SATURATION).contains(v)
                                })
                                .ok_or("preview saturation must be finite and in 1.0..1.8")?,
                        );
                    }
                    _ => return Err("unknown preview option (see --help)".into()),
                }
            }
            let look = match (preset, location, solar_at) {
                (preset, None, None) => headless::PreviewLook::Preset(preset.unwrap_or(PRESETS[0])),
                (None, Some(location), Some(at)) => {
                    let seconds =
                        at.timestamp() as f64 + f64::from(at.timestamp_subsec_nanos()) / 1.0e9;
                    let day = location
                        .day(seconds)
                        .ok_or("sunrise and sunset are unavailable for that date")?;
                    headless::PreviewLook::Solar(day, seconds)
                }
                _ => {
                    return Err(
                        "preview needs both --solar-location and --solar-at, without --preset"
                            .into(),
                    );
                }
            };
            headless::preview(
                Path::new(path),
                size,
                time,
                look,
                saturation.unwrap_or(scene::DEFAULT_SATURATION),
            )
        }
        _ => {
            let mut launch = window::Launch::default();
            let (mut fullscreen, mut windowed, mut display) = (false, false, None);
            let mut args = args.iter();
            while let Some(arg) = args.next() {
                match arg.to_str() {
                    Some("--feed") => launch.feed = true,
                    Some("--fullscreen") => fullscreen = true,
                    Some("--windowed") => windowed = true,
                    Some("--solar-location") if launch.solar_location.is_none() => {
                        launch.solar_location = Some(
                            args.next()
                                .and_then(|v| v.to_str())
                                .ok_or("--solar-location needs latitude,longitude")?
                                .parse()?,
                        );
                    }
                    Some("--display") => {
                        let number = args
                            .next()
                            .and_then(|v| v.to_str())
                            .and_then(|v| v.parse::<usize>().ok())
                            .filter(|n| *n != 0)
                            .ok_or("--display needs a 1-based monitor number")?;
                        display = Some(number);
                    }
                    _ => return Err("use --help for options".into()),
                }
            }
            if display.is_some() && !fullscreen {
                return Err("--display requires --fullscreen".into());
            }
            launch.mode = match (fullscreen, windowed) {
                (true, true) => return Err("--windowed conflicts with --fullscreen".into()),
                (true, false) => window::StartupMode::Fullscreen(display),
                (false, true) => window::StartupMode::Windowed,
                (false, false) => window::StartupMode::Saved,
            };
            window::launch(launch)
        }
    }
}
