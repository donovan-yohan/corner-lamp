use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::Result;

pub const LIVE_PORT: u16 = 47973;
pub const SIZE: [u32; 2] = [64, 40];
const RGB_BYTES: usize = SIZE[0] as usize * SIZE[1] as usize * 3;
const HEADER_BYTES: usize = 20;
const INTERVAL: Duration = Duration::from_millis(100);

pub struct Publisher {
    socket: UdpSocket,
    target: SocketAddrV4,
    prev_attempt: Option<Instant>,
    packet: [u8; HEADER_BYTES + RGB_BYTES],
}

impl Publisher {
    pub fn new(port: u16) -> io::Result<Self> {
        debug_assert_ne!(port, 0);
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.set_nonblocking(true)?;
        let mut packet = [0; HEADER_BYTES + RGB_BYTES];
        packet[..4].copy_from_slice(b"CLF2");
        Ok(Self {
            socket,
            target: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            prev_attempt: None,
            packet,
        })
    }

    pub fn delay(&self) -> Duration {
        self.prev_attempt.map_or(Duration::ZERO, |last| {
            INTERVAL.saturating_sub(last.elapsed())
        })
    }

    pub fn publish_black(&mut self, source_extent: [u32; 2]) -> Result<bool> {
        self.publish(&[0; RGB_BYTES], source_extent)
    }

    pub fn publish(&mut self, rgb: &[u8], source_extent: [u32; 2]) -> Result<bool> {
        if !self.delay().is_zero() {
            return Ok(false);
        }
        if rgb.len() != RGB_BYTES
            || source_extent
                .iter()
                .any(|&side| !(1..=32768).contains(&side))
        {
            return Err("invalid feed image dimensions".into());
        }
        self.packet[HEADER_BYTES..].copy_from_slice(rgb);
        let epoch = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        self.packet[4..12].copy_from_slice(&epoch.to_le_bytes());
        self.packet[12..16].copy_from_slice(&source_extent[0].to_le_bytes());
        self.packet[16..20].copy_from_slice(&source_extent[1].to_le_bytes());
        // Do not block, queue, retransmit, or catch up after a delayed frame.
        let sent = self.socket.send_to(&self.packet, self.target);
        self.prev_attempt = Some(Instant::now());
        match sent {
            Ok(n) if n == self.packet.len() => Ok(true),
            Ok(_) => Err("partial UDP frame send".into()),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(err) => Err(err.into()),
        }
    }
}
