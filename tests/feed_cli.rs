use std::{
    net::{Ipv4Addr, UdpSocket},
    process::{Child, Command},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[test]
fn the_headless_test_cannot_target_the_live_lighting_listener() {
    let output = Command::new(env!("CARGO_BIN_EXE_corner-lamp"))
        .args(["--feed-test", "47973"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("reserved for live lamp output"));
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn feed_test_emits_live_amber_lamp_pixels_and_exits() {
    let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let earliest = epoch_ms();
    let mut app = Process(
        Command::new(env!("CARGO_BIN_EXE_corner-lamp"))
            .args(["--feed-test", &port.to_string()])
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut frames: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut datagram = [0u8; 8000]; // Larger than the wire format: catches oversized packets.
    loop {
        match listener.recv_from(&mut datagram) {
            Ok((n, sender)) => {
                assert_eq!(sender.ip(), Ipv4Addr::LOCALHOST);
                assert_ne!(sender.port(), port);
                assert_eq!(n, 7700, "portrait source extent must be on the wire");
                assert_eq!(&datagram[..4], b"CLF2");
                assert_eq!(
                    u32::from_le_bytes(datagram[12..16].try_into().unwrap()),
                    128
                );
                assert_eq!(
                    u32::from_le_bytes(datagram[16..20].try_into().unwrap()),
                    480
                );
                let stamped = u64::from_le_bytes(datagram[4..12].try_into().unwrap());
                assert!((earliest..=epoch_ms()).contains(&stamped));
                if let Some((previous, _)) = frames.last() {
                    // Allow small wall-clock quantization; rate limiting uses a monotonic clock.
                    assert!(stamped >= previous + 98, "burst: {previous} → {stamped}");
                }
                frames.push((stamped, datagram[20..n].to_vec()));
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if let Some(status) = app.0.try_wait().unwrap() {
                    assert!(status.success(), "headless process failed: {status}");
                    break;
                }
            }
            Err(err) => panic!("loopback receive failed: {err}"),
        }
        assert!(Instant::now() < deadline, "headless process did not exit");
    }
    assert!(
        (18..=20).contains(&frames.len()),
        "expected ~2 s of 10 Hz scene frames, received {}",
        frames.len()
    );
    let span_ms = frames.last().unwrap().0 - frames[0].0;
    assert!(
        (1_650..=2_600).contains(&span_ms),
        "expected ~2 s of frames, got {span_ms} ms"
    );
    let first = &frames[0].1;
    let last = &frames.last().unwrap().1;
    assert!(
        first
            .iter()
            .zip(last)
            .filter(|(a, b)| a.abs_diff(**b) > 8)
            .count()
            > 15
    );
    let pixel = |x: usize, y: usize| &first[(y * 64 + x) * 3..][..3];
    let base = pixel(32, 39);
    let crown = pixel(32, 0);
    assert!(
        base[0] > 165 && base[0] > base[1] && base[1] > base[2],
        "amber floor: {base:?}"
    );
    assert!(
        u16::from(crown[1]) + 45 < u16::from(base[1]),
        "top-down RGB rows: {crown:?} vs {base:?}"
    );
}
