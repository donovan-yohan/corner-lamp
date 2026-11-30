//! Session-only lamp playback. Preferences deliberately do not serialize it.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Running,
    Paused,
    Off,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::Running, Self::Paused, Self::Off];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Off => "Off",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Status,
    Set(Mode),
}

impl Command {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "status" => Self::Status,
            "running" => Self::Set(Mode::Running),
            "paused" => Self::Set(Mode::Paused),
            "off" => Self::Set(Mode::Off),
            _ => return None,
        })
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Request, Server, send};

#[cfg(not(windows))]
pub fn send(_: Command) -> crate::Result<()> {
    Err(
        "live --playback commands are available on Windows; use the inline controls on macOS"
            .into(),
    )
}
