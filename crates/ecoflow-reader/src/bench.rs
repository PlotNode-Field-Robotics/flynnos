//! Bench use from a shell: listen, print what was decoded, and try one write.

use crate::controls::{self, Plan};
use crate::entities::{main_state, pack_state};
use crate::frame::{FrameReader, Key, encode, to_hex};
use crate::snapshot::Snapshot;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

pub struct Capture {
    pub snap: Snapshot,
    /// The last raw payload of each kind of frame.
    pub raw: BTreeMap<Key, Vec<u8>>,
    pub frames: u64,
}

/// Read frames for up to `secs` (less once everything has been seen).
pub fn listen<S: Read>(s: &mut S, secs: u64) -> Result<Capture, String> {
    let mut cap = Capture {
        snap: Snapshot::new(),
        raw: BTreeMap::new(),
        frames: 0,
    };
    let mut r = FrameReader::new();
    let mut buf = [0u8; 4096];
    let start = Instant::now();
    let mut ended = false;
    while start.elapsed() < Duration::from_secs(secs) && !ended {
        match s.read(&mut buf) {
            Ok(0) => ended = true,
            Ok(n) => r.push(&buf[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(format!("read failed: {}", e.kind())),
        }
        while let Some(f) = r.next_frame() {
            cap.frames += 1;
            cap.raw.insert(f.key(), f.payload.clone());
            cap.snap.ingest(&f, Instant::now());
        }
        if cap.snap.ready()
            && cap.snap.packs[0].is_some()
            && start.elapsed() > Duration::from_secs(4)
        {
            break;
        }
    }
    if cap.frames == 0 {
        return Err(
            "no frames arrived: is this the unit's address, and is its Wi-Fi awake?".into(),
        );
    }
    Ok(cap)
}

pub fn print_state(cap: &Capture, dump: bool) {
    let s = &cap.snap;
    println!("frames read: {}", cap.frames);
    if !s.ready() {
        println!(
            "the unit has not sent every block yet (product {:?})",
            s.product
        );
    }
    let mut v = json!({"main": Value::Object(main_state(s))});
    for n in 1..=2usize {
        if let Some(p) = &s.packs[n] {
            v[format!("extra{n}")] = Value::Object(pack_state(p));
        }
    }
    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    if dump {
        println!("raw payloads (they contain serial numbers; do not publish them):");
        for ((src, set, id), p) in &cap.raw {
            println!(
                "  src={src} set={set} id={id} len={} {}",
                p.len(),
                to_hex(p)
            );
        }
    }
}

/// Check a write, show it, and with `send` do it and read the result back.
pub fn write_once<S: Read + Write>(
    s: &mut S,
    key: &str,
    text: &str,
    send: bool,
    timeout: Duration,
) -> Result<String, String> {
    let cap = listen(s, 8)?;
    let plan: Plan = controls::plan(key, text, &cap.snap)?;
    let mut out = format!(
        "control {} = {} (state now: {:?})\nframe: {}\n",
        plan.key,
        plan.shown,
        plan.old,
        to_hex(&plan.frame)
    );
    if !send {
        out.push_str("dry run: nothing was sent. Add --yes (and --allow-writes) to write it.\n");
        return Ok(out);
    }
    let sent = Instant::now();
    s.write_all(&plan.frame)
        .map_err(|e| format!("send failed: {}", e.kind()))?;
    let mut snap = cap.snap;
    let mut r = FrameReader::new();
    let mut buf = [0u8; 4096];
    while sent.elapsed() < timeout {
        match s.read(&mut buf) {
            Ok(0) => return Err("the unit closed the connection".into()),
            Ok(n) => r.push(&buf[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(format!("read failed: {}", e.kind())),
        }
        while let Some(f) = r.next_frame() {
            snap.ingest(&f, Instant::now());
        }
        if plan.expect.iter().all(|e| e.holds(&snap, sent)) {
            out.push_str(&format!(
                "written and confirmed in {} ms\n",
                sent.elapsed().as_millis()
            ));
            return Ok(out);
        }
    }
    Err(format!(
        "{out}MISMATCH: the unit did not report the new value within {} s",
        timeout.as_secs()
    ))
}

/// A keep-alive-free request used by tests of the bench path.
pub fn dc_in_current_request() -> Vec<u8> {
    encode(5, 32, 72, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::from_hex;
    use std::io::Cursor;

    /// All fixture frames as a byte stream, then end of stream.
    fn stream() -> Vec<u8> {
        let text = include_str!("../tests/fixtures/delta_pro_frames.txt");
        text.lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .flat_map(|l| from_hex(l.split_once(' ').unwrap().1).unwrap())
            .collect()
    }

    #[test]
    fn listen_reads_the_whole_fixture_stream() {
        let mut c = Cursor::new(stream());
        let cap = listen(&mut c, 5).unwrap();
        assert_eq!(cap.frames, 17);
        assert!(cap.snap.ready());
        assert!(cap.raw.contains_key(&(6, 32, 50)));
        let mut out = Vec::new();
        print_state(&cap, true);
        out.push(());
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn request_is_a_plain_read() {
        let f = dc_in_current_request();
        assert_eq!(f.len(), 18);
        assert_eq!(&f[12..16], &[0x20, 5, 32, 72]);
    }
}
