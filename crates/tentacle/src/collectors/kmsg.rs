//! The kernel log, read from `/dev/kmsg` (one record per read).
//!
//! A record is `PRI,SEQ,TS_USEC,FLAGS[,...];MESSAGE` followed by optional
//! ` KEY=VALUE` continuation lines (`SUBSYSTEM=`, `DEVICE=`). The sequence
//! number of the last record handled in this boot is saved, so a restart
//! resumes where it stopped; a first start begins at the end of the
//! buffer. Reading needs `CAP_SYSLOG` when `kernel.dmesg_restrict` is set
//! (the unit file grants it as an ambient capability).

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Collector, Cursor, Sink, cut};
use crate::util::{due, now_ms, uptime_s};

/// One parsed record.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Sequence number.
    pub seq: u64,
    /// The event.
    pub event: Event,
}

/// Undo /dev/kmsg's `\xNN` escapes.
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1] == b'x'
            && let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&b[i + 2..i + 4]), 16)
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse one /dev/kmsg record. `boot_ms` is the wall-clock time of boot
/// (the record's timestamp is microseconds since boot).
pub fn parse_record(device: &str, rec: &[u8], boot_ms: i64) -> Option<Record> {
    let text = String::from_utf8_lossy(rec);
    let mut lines = text.split('\n');
    let first = lines.next()?;
    let (head, msg) = first.split_once(';')?;
    let mut parts = head.split(',');
    let pri: u32 = parts.next()?.trim().parse().ok()?;
    let seq: u64 = parts.next()?.trim().parse().ok()?;
    let ts_us: i64 = parts.next()?.trim().parse().ok()?;
    let sev = Severity::from_syslog(u8::try_from(pri & 7).unwrap_or(7));
    let facility = pri >> 3;
    let msg = unescape(msg);
    let mut e = Event::new(
        device,
        Source::Kmsg,
        boot_ms + ts_us / 1000,
        sev,
        cut(msg.trim_end(), kora_core::wire::MAX_MESSAGE),
    )
    .with_field("seq", seq.to_string());
    if facility != 0 {
        // Facility 0 is the kernel; others are lines written into
        // /dev/kmsg from user space.
        e = e.with_field("facility", facility.to_string());
    }
    for l in lines {
        let Some(kv) = l.strip_prefix(' ') else {
            continue;
        };
        if let Some((k, v)) = kv.split_once('=') {
            let key = match k {
                "SUBSYSTEM" => "subsystem",
                "DEVICE" => "kdevice",
                _ => continue,
            };
            e = e.with_field(key, cut(&unescape(v), 128));
        }
    }
    Some(Record { seq, event: e })
}

/// The most distinct (interface, protocol, port) keys kept in one window;
/// a port scan past this counts into one overflow key.
const FW_MAX_KEYS: usize = 128;
/// How many keys the summary line names (the rest are counted).
const FW_TOP: usize = 8;

/// The value of `KEY=` in a firewall log line (a whole token).
fn fw_field<'a>(msg: &'a str, key: &str) -> Option<&'a str> {
    msg.split_whitespace()
        .find_map(|t| t.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
}

/// If `msg` is a firewall block line (the kernel's netfilter LOG output:
/// a prefix such as `[UFW BLOCK]` or `IPT-DROP:`, then `IN=... SRC=...
/// DST=... PROTO=...`), its (interface, protocol, destination port).
/// Never any address. Other lines, and UFW's ALLOW/AUDIT lines, are `None`.
pub fn parse_fw_block(msg: &str) -> Option<(String, String, String)> {
    let at = msg.find("IN=")?;
    let prefix = msg[..at].to_ascii_uppercase();
    if !["BLOCK", "DROP", "REJECT"]
        .iter()
        .any(|w| prefix.contains(w))
    {
        return None;
    }
    // A real packet line has both ends and a protocol.
    fw_field(msg, "SRC")?;
    fw_field(msg, "DST")?;
    let proto = fw_field(msg, "PROTO")?.to_ascii_lowercase();
    let iface = fw_field(msg, "IN")
        .filter(|v| !v.is_empty())
        .unwrap_or("none");
    let port = fw_field(msg, "DPT").unwrap_or("-");
    // Bounded, plain text only: these end up in a summary line.
    let clean = |s: &str, n: usize| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            .take(n)
            .collect()
    };
    Some((clean(iface, 16), clean(&proto, 12), clean(port, 6)))
}

/// Firewall block lines rolled up into one summary event per window
/// (FT-905): normal LAN drops by the hundred an hour made a healthy box
/// look sick. Counts per interface, protocol and destination port; no
/// addresses are kept.
#[derive(Debug, Clone)]
pub struct FwRollup {
    window_ms: i64,
    started_ms: i64,
    counts: BTreeMap<(String, String, String), u64>,
    total: u64,
    last_seq: Option<u64>,
}

impl FwRollup {
    /// A roll-up over windows of `window_s` seconds (at least 10).
    pub fn new(window_s: u64) -> FwRollup {
        FwRollup {
            window_ms: i64::try_from(window_s.max(10).saturating_mul(1000)).unwrap_or(i64::MAX),
            started_ms: 0,
            counts: BTreeMap::new(),
            total: 0,
            last_seq: None,
        }
    }

    /// Count `msg` if it is a firewall block line (true: swallowed).
    pub fn add(&mut self, msg: &str, seq: u64, now_ms: i64) -> bool {
        let Some(key) = parse_fw_block(msg) else {
            return false;
        };
        if self.total == 0 {
            self.started_ms = now_ms;
        }
        let key = if self.counts.contains_key(&key) || self.counts.len() < FW_MAX_KEYS {
            key
        } else {
            ("other".into(), "other".into(), "-".into())
        };
        *self.counts.entry(key).or_insert(0) += 1;
        self.total += 1;
        self.last_seq = Some(seq);
        true
    }

    /// The summary event when the window is over (or `force`), and the
    /// last sequence number it covers. Empties the window.
    pub fn flush(
        &mut self,
        device: &str,
        now_ms: i64,
        force: bool,
    ) -> Option<(Event, Option<u64>)> {
        if self.total == 0 || (!force && !due(now_ms, self.started_ms, self.window_ms)) {
            return None;
        }
        let mut rows: Vec<_> = std::mem::take(&mut self.counts).into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let total = std::mem::take(&mut self.total);
        let secs = ((now_ms - self.started_ms).max(0) + 999) / 1000;
        let more = rows.len().saturating_sub(FW_TOP);
        let mut parts: Vec<String> = rows
            .iter()
            .take(FW_TOP)
            .map(|((i, p, d), n)| {
                if d == "-" {
                    format!("{i} {p} x{n}")
                } else {
                    format!("{i} {p}/{d} x{n}")
                }
            })
            .collect();
        if more > 0 {
            parts.push(format!("{more} more"));
        }
        let msg = format!(
            "firewall dropped {total} packets in {secs}s: {}",
            parts.join(", ")
        );
        let e = Event::new(device, Source::Kmsg, now_ms, Severity::Notice, msg)
            .with_field("fw_blocked", total.to_string())
            .with_field("fw_window_s", secs.to_string())
            .with_field("fw_keys", rows.len().to_string());
        Some((e, self.last_seq.take()))
    }
}

/// The kernel log collector.
pub struct Kmsg {
    path: PathBuf,
    proc_root: PathBuf,
    resume: Option<(String, u64)>,
    live: Arc<AtomicBool>,
    rollup: Option<FwRollup>,
}

impl Kmsg {
    /// A collector over `path`, resuming after `(boot id, seq)` when the
    /// boot is the same.
    pub fn new(
        path: PathBuf,
        proc_root: PathBuf,
        resume: Option<(String, u64)>,
        live: Arc<AtomicBool>,
    ) -> Kmsg {
        Kmsg {
            path,
            proc_root,
            resume,
            live,
            rollup: None,
        }
    }

    /// Roll firewall block lines up into one summary per `window_s`.
    #[must_use]
    pub fn with_firewall_rollup(mut self, window_s: u64) -> Kmsg {
        self.rollup = Some(FwRollup::new(window_s));
        self
    }
}

/// Emit the roll-up's summary when its window is over (or `force`).
fn flush_rollup(rollup: &mut Option<FwRollup>, sink: &mut Sink, boot: Option<&str>, force: bool) {
    let Some(r) = rollup else { return };
    if let Some((e, seq)) = r.flush(sink.device(), now_ms(), force) {
        let cursor = match (boot, seq) {
            (Some(b), Some(seq)) => Some(Cursor::Kmsg {
                boot: b.to_string(),
                seq,
            }),
            _ => None,
        };
        sink.emit_raw(e, cursor);
    }
}

/// Split a saved kernel log (records in /dev/kmsg format, one per line,
/// continuation lines starting with a space) into records.
pub fn split_records(text: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    for line in text.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(b" ") {
            if let Some(last) = out.last_mut() {
                last.push(b'\n');
                last.extend_from_slice(line);
            }
            continue;
        }
        out.push(line.to_vec());
    }
    out
}

/// A regular file instead of /dev/kmsg: replay it once (tests and the
/// Proving Ground's replays), then idle.
fn replay(
    f: &mut std::fs::File,
    sink: &mut Sink,
    rollup: &mut Option<FwRollup>,
) -> Result<(), String> {
    let mut text = Vec::new();
    f.take(16 * 1024 * 1024)
        .read_to_end(&mut text)
        .map_err(|e| format!("read kmsg replay: {}", e.kind()))?;
    let boot_ms = now_ms();
    sink.set_ok();
    for rec in split_records(&text) {
        if let Some(r) = parse_record(sink.device(), &rec, boot_ms) {
            if let Some(fw) = rollup
                && fw.add(&r.event.message, r.seq, now_ms())
            {
                continue;
            }
            sink.emit(r.event);
        }
    }
    flush_rollup(rollup, sink, None, true);
    while sink.sleep(Duration::from_secs(3600)) {}
    Ok(())
}

/// When this boot began by the wall clock as it is at `now_ms`.
fn boot_time_ms(proc_root: &std::path::Path, now_ms: i64) -> i64 {
    now_ms - uptime_s(proc_root).map_or(0, |u| (u * 1000.0) as i64)
}

/// The current boot id.
pub fn boot_id(proc_root: &std::path::Path) -> String {
    std::fs::read_to_string(proc_root.join("sys/kernel/random/boot_id"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

struct LiveFlag(Arc<AtomicBool>);

impl Drop for LiveFlag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl Collector for Kmsg {
    fn name(&self) -> &'static str {
        "kmsg"
    }

    fn run(&mut self, sink: &mut Sink) -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NONBLOCK);
        }
        let mut f = opts
            .open(&self.path)
            .map_err(|e| format!("open {}: {}", self.path.display(), e.kind()))?;
        if f.metadata().is_ok_and(|m| m.is_file()) {
            return replay(&mut f, sink, &mut self.rollup);
        }
        let boot = boot_id(&self.proc_root);
        let skip_to = match &self.resume {
            Some((b, seq)) if *b == boot && !boot.is_empty() => Some(*seq),
            _ => {
                // First start in this boot: only new records.
                let _ = f.seek(SeekFrom::End(0));
                None
            }
        };
        let mut boot_ms = boot_time_ms(&self.proc_root, now_ms());
        self.live.store(true, Ordering::Relaxed);
        let _live = LiveFlag(Arc::clone(&self.live));
        sink.set_ok();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            if sink.stopped() {
                flush_rollup(&mut self.rollup, sink, Some(&boot), true);
                return Ok(());
            }
            flush_rollup(&mut self.rollup, sink, Some(&boot), false);
            match f.read(&mut buf) {
                Ok(0) => {
                    if !sink.sleep(Duration::from_millis(250)) {
                        flush_rollup(&mut self.rollup, sink, Some(&boot), true);
                        return Ok(());
                    }
                }
                Ok(n) => {
                    // The clock may have been set since the start (a board
                    // with no clock of its own boots at the wrong time).
                    let fresh = boot_time_ms(&self.proc_root, now_ms());
                    if fresh.abs_diff(boot_ms) > 1000 {
                        boot_ms = fresh;
                    }
                    let Some(r) = parse_record(sink.device(), &buf[..n], boot_ms) else {
                        continue;
                    };
                    if skip_to.is_some_and(|s| r.seq <= s) {
                        continue;
                    }
                    self.resume = Some((boot.clone(), r.seq));
                    if let Some(fw) = &mut self.rollup
                        && fw.add(&r.event.message, r.seq, now_ms())
                    {
                        continue;
                    }
                    sink.emit_raw(
                        r.event,
                        Some(Cursor::Kmsg {
                            boot: boot.clone(),
                            seq: r.seq,
                        }),
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if !sink.sleep(Duration::from_millis(250)) {
                        flush_rollup(&mut self.rollup, sink, Some(&boot), true);
                        return Ok(());
                    }
                }
                // Records were overwritten before we read them (EPIPE).
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => continue,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("read kmsg: {}", e.kind())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK: &str = "[UFW BLOCK] IN=eth0 OUT= MAC=aa:bb:cc:dd:ee:ff:11:22:33:44:55:66:08:00 \
        SRC=192.0.2.10 DST=192.0.2.20 LEN=60 TOS=0x00 PREC=0x00 TTL=64 ID=1 DF PROTO=TCP \
        SPT=51000 DPT=22 WINDOW=64240 RES=0x00 SYN URGP=0";

    #[test]
    fn parses_block_lines_without_addresses() {
        let (i, p, d) = parse_fw_block(BLOCK).unwrap();
        assert_eq!((i.as_str(), p.as_str(), d.as_str()), ("eth0", "tcp", "22"));
        let icmp = "[UFW BLOCK] IN=wlan0 OUT= SRC=192.0.2.1 DST=192.0.2.2 PROTO=ICMP TYPE=8";
        assert_eq!(
            parse_fw_block(icmp),
            Some(("wlan0".into(), "icmp".into(), "-".into()))
        );
        let ipt = "IPT-DROP: IN=eth1 OUT= SRC=192.0.2.1 DST=192.0.2.2 PROTO=UDP SPT=1 DPT=5353";
        assert!(parse_fw_block(ipt).is_some());
    }

    #[test]
    fn other_lines_are_not_blocks() {
        for m in [
            "usb 1-1: new high-speed USB device",
            "[UFW ALLOW] IN=eth0 OUT= SRC=192.0.2.1 DST=192.0.2.2 PROTO=TCP DPT=22",
            "[UFW AUDIT] IN=eth0 OUT= SRC=192.0.2.1 DST=192.0.2.2 PROTO=TCP DPT=22",
            "Out of memory: Killed process 123 (x) total-vm:1kB, IN=1",
            "[UFW BLOCK] garbled with no addresses",
        ] {
            assert!(parse_fw_block(m).is_none(), "{m}");
        }
    }

    #[test]
    fn rolls_up_counts_per_interface_protocol_port() {
        let mut r = FwRollup::new(60);
        let udp = BLOCK
            .replace("PROTO=TCP", "PROTO=UDP")
            .replace("DPT=22", "DPT=5353");
        for n in 0..5 {
            assert!(r.add(BLOCK, n, 1_000));
        }
        for n in 5..7 {
            assert!(r.add(&udp, n, 2_000));
        }
        assert!(!r.add("kernel: something else", 7, 2_000));
        assert!(
            r.flush("DV-0", 30_000, false).is_none(),
            "window still open"
        );
        let (e, seq) = r.flush("DV-0", 61_000, false).unwrap();
        assert_eq!(seq, Some(6));
        assert_eq!(e.severity, Severity::Notice);
        assert_eq!(
            e.message,
            "firewall dropped 7 packets in 60s: eth0 tcp/22 x5, eth0 udp/5353 x2"
        );
        assert_eq!(e.fields.get("fw_blocked").map(String::as_str), Some("7"));
        assert!(!e.message.contains("192.0.2"), "no addresses");
        assert!(r.flush("DV-0", 200_000, true).is_none(), "emptied");
    }

    #[test]
    fn a_clock_set_back_does_not_hold_the_window_open() {
        let mut r = FwRollup::new(60);
        assert!(r.add(BLOCK, 0, 48 * 3_600_000));
        assert!(r.flush("DV-0", 0, false).is_some());
    }

    #[test]
    fn many_ports_stay_bounded() {
        let mut r = FwRollup::new(10);
        for port in 0..1000 {
            let m = BLOCK.replace("DPT=22", &format!("DPT={port}"));
            assert!(r.add(&m, port, 0));
        }
        let (e, _) = r.flush("DV-0", 0, true).unwrap();
        assert!(e.message.starts_with("firewall dropped 1000 packets"));
        assert!(e.message.contains("more"));
        assert!(e.message.len() < 400);
    }
}
