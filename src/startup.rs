//! Saved launch placement and opt-in loopback output.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use winit::monitor::MonitorHandle;

const HEADER: &str = "corner-lamp-startup-v1";
const MAX_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayId(String);

impl DisplayId {
    fn new(id: String) -> Option<Self> {
        let valid_prefix = id.starts_with("win:\\\\?\\display#") || id.starts_with("mac:");
        (valid_prefix && id.len() <= 512 && !id.chars().any(char::is_control)).then_some(Self(id))
    }
}

#[derive(Default)]
pub struct Startup {
    path: Option<PathBuf>,
    pub fullscreen_on: Option<DisplayId>,
    pub feed: bool,
}

impl Startup {
    pub fn load() -> (Self, Option<String>) {
        let mut startup = Self {
            path: platform_directory().map(|dir| dir.join("Corner Lamp").join("startup-v1.txt")),
            fullscreen_on: None,
            feed: false,
        };
        let error = startup
            .read()
            .err()
            .map(|err| format!("Could not read startup preference: {err}"));
        (startup, error)
    }

    fn read(&mut self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let mut data = String::new();
        file.take(MAX_BYTES as u64 + 1).read_to_string(&mut data)?;
        let mut lines = data.lines();
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid startup preference");
        if data.len() > MAX_BYTES || lines.next() != Some(HEADER) {
            return Err(invalid());
        }
        let id = match lines.next() {
            Some("windowed") => None,
            Some(line) => Some(DisplayId::new(line.to_owned()).ok_or_else(invalid)?),
            None => return Err(invalid()),
        };
        let feed = match lines.next() {
            Some("feed=on") => true,
            Some("feed=off") | None => false,
            _ => return Err(invalid()),
        };
        if lines.next().is_some() {
            return Err(invalid());
        }
        self.fullscreen_on = id;
        self.feed = feed;
        Ok(())
    }

    pub fn save(&mut self, id: Option<DisplayId>, feed: bool) -> io::Result<()> {
        let path = self.path.as_ref().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "no user preference directory")
        })?;
        if id.is_some() || feed {
            let display = id.as_ref().map_or("windowed", |id| id.0.as_str());
            let output = if feed { "on" } else { "off" };
            replace_preference(
                path,
                format!("{HEADER}\n{display}\nfeed={output}\n").as_bytes(),
            )?;
        } else if let Err(err) = fs::remove_file(path)
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(err);
        }
        self.fullscreen_on = id;
        self.feed = feed;
        Ok(())
    }
}

pub(crate) fn replace_preference(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = path.parent().expect("preference file has a parent");
    fs::create_dir_all(dir)?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = dir.join(format!(
        "preference-{}-{time}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = written.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(tmp);
        return Err(err);
    }
    Ok(())
}

pub(crate) fn platform_directory() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let path = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let path = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let path: Option<PathBuf> = None;
    path.filter(|path| path.is_absolute())
}

pub fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

#[cfg(target_os = "windows")]
pub fn display_id(monitor: &MonitorHandle) -> Option<DisplayId> {
    use windows_sys::Win32::{
        Graphics::Gdi::{DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW},
        UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME,
    };
    let adapter: Vec<u16> = monitor.name()?.encode_utf16().chain([0]).collect();
    let mut identity = None;
    for index in 0..32 {
        let mut device = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // The NUL-terminated adapter is Winit's GDI source name. Ask the OS
        // for the active monitor interface, not the reassignable DISPLAYn.
        if unsafe {
            EnumDisplayDevicesW(
                adapter.as_ptr(),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        } == 0
        {
            return identity;
        }
        if device.StateFlags & DISPLAY_DEVICE_ACTIVE == 0 {
            continue;
        }
        let len = device.DeviceID.iter().position(|&u| u == 0)?;
        let path = String::from_utf16(&device.DeviceID[..len]).ok()?;
        let id = DisplayId::new(format!("win:{}", path.to_ascii_lowercase()))?;
        if identity.as_ref().is_some_and(|previous| previous != &id) {
            return None; // Mirrored source with multiple physical targets.
        }
        identity = Some(id);
    }
    None
}

#[cfg(target_os = "macos")]
pub fn display_id(monitor: &MonitorHandle) -> Option<DisplayId> {
    use core_foundation::{
        base::TCFType,
        uuid::{CFUUID, CFUUIDGetUUIDBytes, CFUUIDRef},
    };
    use winit::platform::macos::MonitorHandleExtMacOS;
    #[link(name = "ColorSync", kind = "framework")]
    unsafe extern "C" {
        fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> CFUUIDRef;
    }
    // The display ID is session-specific; ColorSync supplies its persistent UUID.
    let uuid = unsafe { CGDisplayCreateUUIDFromDisplayID(monitor.native_id()) };
    if uuid.is_null() {
        return None;
    }
    let uuid = unsafe { CFUUID::wrap_under_create_rule(uuid) };
    let b = unsafe { CFUUIDGetUUIDBytes(uuid.as_concrete_TypeRef()) };
    let bytes = [
        b.byte0, b.byte1, b.byte2, b.byte3, b.byte4, b.byte5, b.byte6, b.byte7, b.byte8, b.byte9,
        b.byte10, b.byte11, b.byte12, b.byte13, b.byte14, b.byte15,
    ];
    use std::fmt::Write as _;
    let mut id = String::from("mac:");
    for byte in bytes {
        write!(id, "{byte:02x}").expect("String write");
    }
    DisplayId::new(id)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn display_id(_: &MonitorHandle) -> Option<DisplayId> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_survives_reload_and_can_be_replaced_or_cleared() {
        let dir = std::env::temp_dir().join(format!("corner-lamp-startup-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let dir = Cleanup(dir);
        let fresh = || Startup {
            path: Some(dir.0.join("startup-v1.txt")),
            fullscreen_on: None,
            feed: false,
        };
        let mut saved = fresh();
        saved.read().unwrap();
        assert_eq!(saved.fullscreen_on, None);
        for id in [
            "mac:00000000000000000000000000000001",
            r"win:\\?\display#other",
        ] {
            let id = DisplayId::new(id.into()).unwrap();
            saved.save(Some(id.clone()), true).unwrap();
            let mut reopened = fresh();
            reopened.read().unwrap();
            assert_eq!(reopened.fullscreen_on, Some(id));
            assert!(reopened.feed);
        }
        saved.save(None, true).unwrap();
        let mut reopened = fresh();
        reopened.read().unwrap();
        assert!(reopened.feed && reopened.fullscreen_on.is_none());
        fs::write(
            saved.path.as_ref().unwrap(),
            b"corner-lamp-startup-v1\nDISPLAY2\n",
        )
        .unwrap();
        assert_eq!(
            fresh().read().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        saved.save(None, false).unwrap();
        let mut reopened = fresh();
        reopened.read().unwrap();
        assert_eq!(reopened.fullscreen_on, None);
    }

    #[test]
    fn saved_identity_does_not_choose_a_display_by_index_or_on_ambiguity() {
        let selected = "y70";
        let resolve = |monitors: &[(&str, usize)]| {
            unique(
                monitors
                    .iter()
                    .filter(|(id, _)| *id == selected)
                    .map(|(_, i)| *i),
            )
        };
        assert_eq!(resolve(&[("main", 1), ("y70", 2)]), Some(2));
        assert_eq!(resolve(&[("y70", 1), ("main", 2)]), Some(1));
        assert_eq!(resolve(&[("main", 1), ("other", 2)]), None);
        assert_eq!(resolve(&[("y70", 1), ("y70", 2)]), None);
    }
}
