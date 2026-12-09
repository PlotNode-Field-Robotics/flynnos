//! A fake DELTA Pro for end-to-end tests (the Home Assistant test bench and the
//! unit tests). It replays the scrubbed frames from `tests/fixtures` and, like
//! the real unit, changes its pushed state when it receives a control frame.
//! Nothing here talks to a real device.

use crate::crc::crc16;
use crate::frame::{Frame, FrameReader, from_hex, to_hex};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FIXTURES: &str = include_str!("../tests/fixtures/delta_pro_frames.txt");

/// Frames the real unit pushes on its own (the rest of the fixture file are
/// replies to requests and are not replayed).
const PUSHED: [&str; 12] = [
    "product_info_pd",
    "product_info_ems",
    "product_info_inv",
    "product_info_mppt",
    "product_info_extra",
    "pd",
    "ems",
    "inv",
    "mppt",
    "bms_main",
    "bms_extra",
    "kit",
];

pub struct FakeUnit {
    frames: Vec<(String, Vec<u8>)>,
    /// Every control frame received: (dst, cmd_set, cmd_id, data).
    pub writes: Vec<(u8, u8, u8, Vec<u8>)>,
    /// A power-off frame (2/32/41) arrived: the fake stops talking and closes
    /// the link, like the real unit switching off. It stays off.
    pub off: bool,
}

impl Default for FakeUnit {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeUnit {
    pub fn new() -> Self {
        let frames = FIXTURES
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let (n, h) = l.split_once(' ')?;
                PUSHED
                    .contains(&n)
                    .then(|| (n.to_string(), from_hex(h).unwrap_or_default()))
            })
            .collect();
        FakeUnit {
            frames,
            writes: Vec::new(),
            off: false,
        }
    }

    /// The frames to push, in order.
    pub fn pushes(&self) -> impl Iterator<Item = &Vec<u8>> {
        self.frames.iter().map(|(_, f)| f)
    }

    fn set(&mut self, frame: &str, off: usize, bytes: &[u8]) {
        if let Some((_, f)) = self.frames.iter_mut().find(|(n, _)| n == frame) {
            f[16 + off..16 + off + bytes.len()].copy_from_slice(bytes);
            let n = f.len();
            let c = crc16(&f[..n - 2]);
            f[n - 2..].copy_from_slice(&c.to_le_bytes());
        }
    }

    /// Apply a received frame. Returns true when it was a control the unit knows.
    pub fn receive(&mut self, f: &Frame) -> bool {
        if f.cmd_set != 32 || f.payload.is_empty() {
            return false;
        }
        let d = f.payload.clone();
        let ok = match (f.dst, f.cmd_id) {
            (4, 66) if d.len() == 7 => {
                if d[0] != 255 {
                    self.set("inv", 45, &d[..1]);
                }
                if d[1] != 255 {
                    self.set("inv", 46, &d[1..2]);
                }
                if d[6] != 255 {
                    self.set("inv", 51, &d[6..7]);
                }
                true
            }
            (4, 69) if d.len() == 5 => {
                if d[2..4] != [255, 255] {
                    self.set("inv", 57, &d[2..4]);
                    self.set("inv", 54, &[2]);
                }
                if d[4] != 255 {
                    self.set("inv", 53, &d[4..5]);
                }
                true
            }
            (4, 153) if d.len() == 2 => {
                self.set("inv", 59, &d);
                true
            }
            (5, 81) => {
                self.set("mppt", 56, &d[..1]);
                true
            }
            (5, 71) if d.len() == 4 => {
                self.set("mppt", 61, &d);
                true
            }
            (5, 82) => {
                self.set("mppt", 31, &d[..1]);
                true
            }
            (2, 38) => {
                self.set("pd", 23, &d[..1]);
                true
            }
            (2, 39) if d.len() == 3 => {
                if d[..2] != [255, 255] {
                    self.set("pd", 38, &d[..2]);
                }
                if d[2] != 255 {
                    self.set("pd", 40, &d[2..3]);
                }
                true
            }
            (2, 33) if d.len() == 2 => {
                self.set("pd", 36, &d);
                true
            }
            (2, 95) if d.len() == 2 => {
                self.set("pd", 111, &d[..1]);
                self.set("pd", 112, &d[1..2]);
                true
            }
            (2, 94) if d.len() == 4 => {
                self.set("pd", 114, &d[..1]);
                self.set("pd", 115, &d[1..2]);
                true
            }
            (2, 41) if d.len() == 2 => {
                self.off = true;
                true
            }
            (3, 49) => self.set_ems(12, &d),
            (3, 51) => self.set_ems(43, &d),
            (3, 52) => self.set_ems(44, &d),
            (3, 53) => self.set_ems(45, &d),
            _ => false,
        };
        self.writes
            .push((f.dst, f.cmd_set, f.cmd_id, f.payload.clone()));
        ok
    }

    fn set_ems(&mut self, off: usize, d: &[u8]) -> bool {
        self.set("ems", off, &d[..1]);
        true
    }
}

/// Serve one client until it disconnects or `max` elapses: push every frame each
/// `interval`, apply control frames, and call `on_write` for each one.
pub fn serve_client(
    s: &mut TcpStream,
    unit: &Mutex<FakeUnit>,
    interval: Duration,
    max: Option<Duration>,
    on_write: &mut dyn FnMut(&Frame, bool),
) {
    let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
    let mut reader = FrameReader::new();
    let start = Instant::now();
    let mut last_push: Option<Instant> = None;
    let mut buf = [0u8; 1024];
    while max.is_none_or(|m| start.elapsed() < m) {
        match s.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                reader.push(&buf[..n]);
                while let Some(f) = reader.next_frame() {
                    let known = unit.lock().map(|mut u| u.receive(&f)).unwrap_or(false);
                    on_write(&f, known);
                    last_push = None; // show the change at once
                }
                if unit.lock().map(|u| u.off).unwrap_or(false) {
                    return; // powered off: drop the link
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        if last_push.is_none_or(|t| t.elapsed() >= interval) {
            let frames: Vec<Vec<u8>> = unit
                .lock()
                .map(|u| u.pushes().cloned().collect())
                .unwrap_or_default();
            for f in frames {
                if s.write_all(&f).is_err() {
                    return;
                }
            }
            last_push = Some(Instant::now());
        }
    }
}

/// Listen and serve clients one after another, forever.
pub fn run(listen: &str, interval: Duration, record: Option<String>) -> Result<(), String> {
    let l = TcpListener::bind(listen).map_err(|e| format!("cannot listen: {}", e.kind()))?;
    eprintln!("fake DELTA Pro listening on {listen}");
    let unit = Arc::new(Mutex::new(FakeUnit::new()));
    for conn in l.incoming() {
        let Ok(mut s) = conn else { continue };
        if unit.lock().map(|u| u.off).unwrap_or(false) {
            eprintln!(
                "fake unit is powered off: connection dropped (restart ecoflow-fake to power it on)"
            );
            drop(s);
            continue;
        }
        eprintln!("client connected");
        let mut on_write = |f: &Frame, known: bool| {
            let line = format!(
                "control dst={} set={} id={} data={} known={known}",
                f.dst,
                f.cmd_set,
                f.cmd_id,
                to_hex(&f.payload)
            );
            eprintln!("{line}");
            if let Some(p) = &record
                && let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
            {
                let _ = writeln!(file, "{line}");
            }
        };
        serve_client(&mut s, &unit, interval, None, &mut on_write);
        eprintln!("client gone");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{CONTROLS, Kind, plan};
    use crate::snapshot::Snapshot;
    use std::time::Instant;

    fn snapshot_of(u: &FakeUnit) -> Snapshot {
        let mut s = Snapshot::new();
        let mut r = FrameReader::new();
        for f in u.pushes() {
            r.push(f);
        }
        let t = Instant::now();
        while let Some(f) = r.next_frame() {
            s.ingest(&f, t);
        }
        s
    }

    fn send(u: &mut FakeUnit, frame: &[u8]) -> bool {
        let mut r = FrameReader::new();
        r.push(frame);
        u.receive(&r.next_frame().unwrap())
    }

    #[test]
    fn every_control_changes_the_fake_unit_so_that_the_read_back_holds() {
        let mut u = FakeUnit::new();
        // backup_level needs the reserve on first
        let s = snapshot_of(&u);
        let p = plan("energy_backup", "ON", &s).unwrap();
        assert!(send(&mut u, &p.frame));
        for c in CONTROLS {
            let values: Vec<String> = match c.kind {
                Kind::Switch => vec!["ON".into(), "OFF".into()],
                // the backup level is limited by the discharge and charge limits
                // set earlier in this loop
                Kind::Number { .. } if c.key == "backup_level" => vec!["10".into(), "20".into()],
                Kind::Number { min, max, step, .. } => {
                    vec![min.to_string(), (min + step).min(max).to_string()]
                }
                Kind::Select(o) => o.iter().map(|(l, _)| (*l).to_string()).collect(),
            };
            for v in values {
                if c.key == "backup_level" {
                    let p = plan("energy_backup", "ON", &snapshot_of(&u)).unwrap();
                    assert!(send(&mut u, &p.frame));
                }
                let s = snapshot_of(&u);
                let p = match plan(c.key, &v, &s) {
                    Ok(p) => p,
                    Err(e) => panic!("{} {v}: {e}", c.key),
                };
                assert!(
                    send(&mut u, &p.frame),
                    "{}: fake did not know the frame",
                    c.key
                );
                let after = snapshot_of(&u);
                let since = Instant::now() - Duration::from_secs(60);
                for e in &p.expect {
                    assert!(
                        e.holds(&after, since),
                        "{} {v}: {} not as expected",
                        c.key,
                        e.key
                    );
                }
            }
        }
        assert!(u.writes.len() > CONTROLS.len());
    }

    #[test]
    fn unknown_frames_are_not_applied() {
        let mut u = FakeUnit::new();
        // factory reset is not something the reader can send; the fake ignores it
        assert!(!send(&mut u, &crate::frame::encode(2, 32, 3, &[1])));
        assert_eq!(u.writes.len(), 1, "but it is recorded");
        assert!(!u.off);
    }

    #[test]
    fn power_off_switches_the_fake_off() {
        let mut u = FakeUnit::new();
        let p = crate::controls::plan_power_off("PRESS", &snapshot_of(&u)).unwrap();
        assert!(send(&mut u, &p.frame));
        assert!(u.off);
    }

    #[test]
    fn pushes_are_valid_frames() {
        let u = FakeUnit::new();
        assert_eq!(u.pushes().count(), PUSHED.len());
        assert!(snapshot_of(&u).ready());
    }
}
