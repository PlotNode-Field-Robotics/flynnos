//! The kernel log, read from `/dev/kmsg` (one record per read).
//!
//! A record is `PRI,SEQ,TS_USEC,FLAGS[,...];MESSAGE` followed by optional
//! ` KEY=VALUE` continuation lines (`SUBSYSTEM=`, `DEVICE=`). The sequence
//! number of the last record handled in this boot is saved, so a restart
//! resumes where it stopped; a first start begins at the end of the
//! buffer. Reading needs `CAP_SYSLOG` when `kernel.dmesg_restrict` is set
//! (the unit file grants it as an ambient capability).

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kora_core::{Event, Severity, Source};

use super::{Collector, Cursor, Sink, cut};
use crate::util::{now_ms, uptime_s};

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

/// The kernel log collector.
pub struct Kmsg {
    path: PathBuf,
    proc_root: PathBuf,
    resume: Option<(String, u64)>,
    live: Arc<AtomicBool>,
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
        }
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
fn replay(f: &mut std::fs::File, sink: &mut Sink) -> Result<(), String> {
    let mut text = Vec::new();
    f.take(16 * 1024 * 1024)
        .read_to_end(&mut text)
        .map_err(|e| format!("read kmsg replay: {}", e.kind()))?;
    let boot_ms = now_ms();
    sink.set_ok();
    for rec in split_records(&text) {
        if let Some(r) = parse_record(sink.device(), &rec, boot_ms) {
            sink.emit(r.event);
        }
    }
    while sink.sleep(Duration::from_secs(3600)) {}
    Ok(())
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
            return replay(&mut f, sink);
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
        let up_ms = uptime_s(&self.proc_root).map_or(0, |u| (u * 1000.0) as i64);
        let boot_ms = now_ms() - up_ms;
        self.live.store(true, Ordering::Relaxed);
        let _live = LiveFlag(Arc::clone(&self.live));
        sink.set_ok();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            if sink.stopped() {
                return Ok(());
            }
            match f.read(&mut buf) {
                Ok(0) => {
                    if !sink.sleep(Duration::from_millis(250)) {
                        return Ok(());
                    }
                }
                Ok(n) => {
                    let Some(r) = parse_record(sink.device(), &buf[..n], boot_ms) else {
                        continue;
                    };
                    if skip_to.is_some_and(|s| r.seq <= s) {
                        continue;
                    }
                    self.resume = Some((boot.clone(), r.seq));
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
