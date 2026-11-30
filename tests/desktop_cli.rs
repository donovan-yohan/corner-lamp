use std::{ffi::OsString, process::Command};

fn lamp_exe() -> OsString {
    std::env::var_os("CORNER_LAMP_TEST_EXE")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_corner-lamp").into())
}

#[test]
fn desktop_flags_are_discoverable_and_bad_display_options_fail_before_launch() {
    let run = |args: &[&str]| Command::new(lamp_exe()).args(args).output().unwrap();
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("[--feed] [--fullscreen [--display N]]")
    );
    let wrong = run(&["--fullscreen", "--display", "0"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("1-based"));
    let wrong = run(&["--display", "2"]);
    assert!(!wrong.status.success());
    assert!(String::from_utf8_lossy(&wrong.stderr).contains("--display requires --fullscreen"));
}

#[test]
fn playback_help_and_validation_do_not_start_a_second_lamp() {
    let run = |args: &[&str]| Command::new(lamp_exe()).args(args).output().unwrap();
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("--playback <running|paused|off|status>")
    );
    for args in [
        vec!["--playback"],
        vec!["--playback", "Paused"],
        vec!["--playback", "off", "--feed"],
    ] {
        let result = run(&args);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("--playback needs one of: running, paused, off, status")
        );
    }
    #[cfg(not(windows))]
    for mode in ["running", "paused", "off", "status"] {
        let result = run(&["--playback", mode]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("live --playback commands are available on Windows")
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_launcher_uses_the_gui_subsystem() {
    let image = std::fs::read(lamp_exe()).unwrap();
    assert_eq!(&image[..2], b"MZ");
    let pe = u32::from_le_bytes(image[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&image[pe..pe + 4], b"PE\0\0");
    let optional = pe + 24;
    assert!(matches!(
        u16::from_le_bytes(image[optional..optional + 2].try_into().unwrap()),
        0x10b | 0x20b
    ));
    let subsystem = u16::from_le_bytes(image[optional + 68..optional + 70].try_into().unwrap());
    assert_eq!(
        subsystem, 2,
        "Corner Lamp must use IMAGE_SUBSYSTEM_WINDOWS_GUI"
    );
}
