//! A device whose clock is wrong (FT-1865), report only: one condition per
//! device, raised and closed like any other ([`condition`]).
//!
//! **The reading.** A heartbeat carries the device's time when it was made,
//! and its batch the device's time when it was sent. Only a heartbeat made
//! just before it was sent is **live** ([`LIVE_AGE_MS`]): both times are the
//! device's own, so a wrong clock does not hide a heartbeat that waited. A
//! held-back or replayed one is not read. The clock is off when the
//! heartbeat's time and the send time are both more than [`OFF_MS`] from
//! Kora's receive time, for [`SUSTAIN_MS`] with no right reading in between.
//!
//! A batch Kora refuses as more than a day off has no live heartbeat to read
//! (it is kept and sent again as it was); its send time, stamped anew at
//! each send, is the reading.
//!
//! **No offset known.** Without chrony the Tentacle only says whether the
//! clock is synchronized; "not" for [`SUSTAIN_MS`] raises the same row.
//! Where chrony says the clock is off, `clock_drift` reports it and this
//! says nothing.
//!
//! **Kora's own clock.** When most devices reporting differ from her by the
//! same amount, the one that is wrong is likely her: one row says so, and no
//! device gets one. That row's fingerprint is not a condition's, so it ends
//! when nothing keeps it current (also under an older Kora, after a roll
//! back: no heartbeat ever closes a condition of hers).

use super::*;

const OFF_MS: i64 = 2 * 60 * 1000;
const SUSTAIN_MS: i64 = 15 * 60 * 1000;
/// Readings further apart than this are not one run.
const RUN_GAP_MS: i64 = 5 * 60 * 1000;
/// Network samples come every two minutes.
const SAMPLE_GAP_MS: i64 = 10 * 60 * 1000;
/// A live heartbeat's age when sent, on the device's clock.
const LIVE_AGE_MS: std::ops::RangeInclusive<i64> = -5_000..=90_000;
/// How long what chrony said about an offset counts.
const CHRONY_MS: i64 = 30 * 60 * 1000;
/// Offsets this close are the same amount.
const SAME_MS: i64 = 90 * 1000;
pub(super) const CONDITION: &str = "clock_wrong";
/// Refused batches are read this often.
const REFUSED_EVERY_MS: i64 = 60 * 1000;
const SUBJECT: &str = "clock";
/// The "device" of the row about Kora's own clock, and its fingerprint.
const SERVER: &str = "kora";
const SERVER_FINGERPRINT: &str = "clock:server";

/// What is known about one device's clock. Every time is Kora's.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct ClockWatch {
    /// The last reading, and what it was.
    #[serde(default)]
    at_ms: i64,
    #[serde(default)]
    offset_ms: i64,
    /// Off in every reading since (0: the last one was right).
    #[serde(default)]
    off_since: i64,
    /// Not synchronized and no offset known since, and last said.
    #[serde(default)]
    unsync_since: i64,
    #[serde(default)]
    unsync_at: i64,
    /// Chrony last said the clock is well off.
    #[serde(default)]
    chrony_at: i64,
}

impl ClockWatch {
    fn read(&mut self, offset_ms: i64, off: bool, now_ms: i64) {
        let new_run = self.off_since == 0
            || !(0..=RUN_GAP_MS).contains(&(now_ms - self.at_ms))
            || self.offset_ms.signum() != offset_ms.signum();
        if !off {
            self.off_since = 0;
        } else if new_run {
            self.off_since = now_ms;
        }
        self.at_ms = now_ms;
        self.offset_ms = offset_ms;
    }
}

fn fingerprint(device: &str) -> String {
    if device == SERVER {
        return SERVER_FINGERPRINT.to_string();
    }
    format!("{}{device}:{CONDITION}:{SUBJECT}", condition::PREFIX)
}

impl Engine {
    /// Is this the incident of a wrong clock?
    pub(crate) fn is_clock(rec: &IncidentRecord) -> bool {
        rec.fingerprint == SERVER_FINGERPRINT
            || (rec.fingerprint.starts_with(condition::PREFIX)
                && rec.fingerprint.ends_with(":clock_wrong:clock"))
    }

    /// Read a taken batch of `device`. Gives the incidents raised.
    pub fn note_clock(
        &mut self,
        device: &str,
        sent_ms: i64,
        heartbeats: &[kora_core::wire::Heartbeat],
        events: &[Event],
        now_ms: i64,
    ) -> Vec<String> {
        let w = self.clocks.entry(device.to_string()).or_default();
        let live = |t: i64| LIVE_AGE_MS.contains(&sent_ms.saturating_sub(t));
        for e in events {
            let age = sent_ms.saturating_sub(e.time_ms);
            if e.device != device
                || e.source != Source::Network
                || e.field("sample") != Some("network")
                || !(0..=SAMPLE_GAP_MS).contains(&age)
            {
                continue;
            }
            if let Some(offset) = e.field("clock_offset_ms") {
                w.unsync_since = 0;
                if offset
                    .parse::<i64>()
                    .is_ok_and(|o| o.saturating_abs() > OFF_MS / 2)
                {
                    w.chrony_at = now_ms;
                }
            } else if e.field("ntp_synced") == Some("false") {
                if w.unsync_since == 0 || now_ms - w.unsync_at > SAMPLE_GAP_MS {
                    w.unsync_since = now_ms;
                }
                w.unsync_at = now_ms;
            } else if e.field("ntp_synced") == Some("true") {
                w.unsync_since = 0;
            }
        }
        if let Some(h) = heartbeats
            .iter()
            .filter(|h| live(h.time_ms))
            .max_by_key(|h| h.seq)
        {
            let made = h.time_ms.saturating_sub(now_ms);
            let sent = sent_ms.saturating_sub(now_ms);
            let off = made.saturating_abs() > OFF_MS
                && sent.saturating_abs() > OFF_MS
                && made.signum() == sent.signum();
            w.read(sent, off, now_ms);
            // it reads right and has not said "not synchronized" for a
            // while: nothing says so any more
            if !off && now_ms - w.unsync_at > SAMPLE_GAP_MS {
                w.unsync_since = 0;
            }
        }
        self.judge_clock(device, now_ms)
    }

    /// Read the send time of a batch refused as far too old or new. `None`:
    /// this device was read less than a minute ago, nothing changed.
    pub fn note_refused_clock(
        &mut self,
        device: &str,
        sent_ms: i64,
        now_ms: i64,
    ) -> Option<Vec<String>> {
        let w = self.clocks.entry(device.to_string()).or_default();
        if (0..REFUSED_EVERY_MS).contains(&(now_ms - w.at_ms)) {
            return None;
        }
        w.read(sent_ms.saturating_sub(now_ms), true, now_ms);
        Some(self.judge_clock(device, now_ms))
    }

    /// The devices read lately.
    fn fresh_clocks(&self, now_ms: i64) -> impl Iterator<Item = &ClockWatch> {
        self.clocks
            .values()
            .filter(move |w| (0..=RUN_GAP_MS).contains(&(now_ms - w.at_ms)))
    }

    /// Do most of them differ from Kora by about `offset`?
    fn most_are_off_by(&self, offset: i64, now_ms: i64) -> bool {
        let same = self
            .fresh_clocks(now_ms)
            .filter(|w| w.off_since != 0 && w.offset_ms.abs_diff(offset) <= SAME_MS.unsigned_abs())
            .count();
        same >= 2 && same * 2 > self.fresh_clocks(now_ms).count()
    }

    fn open_clock(&self, device: &str) -> Option<String> {
        let fp = fingerprint(device);
        self.incidents
            .values()
            .find(|r| r.is_open() && r.fingerprint == fp)
            .map(|r| r.id.clone())
    }

    /// Raise (`Some(message)`) or close the clock condition of `device`.
    fn say_clock(&mut self, device: &str, over: Option<&str>, now_ms: i64) -> Vec<String> {
        let message = over.unwrap_or("the clock is right again");
        let state = if over.is_some() { "over" } else { "cleared" };
        // her own row is not a condition's to close (see the fingerprint)
        if over.is_none() && device == SERVER {
            if let Some(id) = self.open_clock(SERVER)
                && let Some(r) = self.incidents.get_mut(&id)
            {
                r.closed_ms = Some(now_ms);
                r.last_ms = now_ms;
                self.dirty.insert(id);
            }
            return Vec::new();
        }
        let e = Event::new(device, Source::Metrics, now_ms, Severity::Error, message)
            .with_field("condition", CONDITION)
            .with_field("subject", SUBJECT)
            .with_field("state", state);
        let touched = self.condition(&e, CONDITION, SUBJECT, now_ms).touched;
        if device == SERVER {
            for id in &touched {
                if let Some(r) = self.incidents.get_mut(id) {
                    r.fingerprint = SERVER_FINGERPRINT.to_string();
                }
            }
        }
        touched
    }

    fn judge_clock(&mut self, device: &str, now_ms: i64) -> Vec<String> {
        // her own clock is right again once most readings are
        let fresh: Vec<bool> = self
            .fresh_clocks(now_ms)
            .map(|w| w.off_since != 0)
            .collect();
        if !fresh.is_empty()
            && let Some(id) = self.open_clock(SERVER)
        {
            if fresh.iter().filter(|off| **off).count() * 2 <= fresh.len() {
                self.say_clock(SERVER, None, now_ms);
            } else if let Some(r) = self.incidents.get_mut(&id) {
                r.last_ms = r.last_ms.max(now_ms);
            }
        }
        let Some(w) = self.clocks.get(device).cloned() else {
            return Vec::new();
        };
        let off = w.off_since != 0 && now_ms - w.off_since >= SUSTAIN_MS && w.at_ms == now_ms;
        let unsync = w.unsync_since != 0
            && now_ms - w.unsync_at <= SAMPLE_GAP_MS
            && now_ms - w.unsync_since >= SUSTAIN_MS;
        let chrony = (w.chrony_at != 0 && now_ms - w.chrony_at <= CHRONY_MS)
            || self.incidents.values().any(|r| {
                r.is_open()
                    && r.devices.iter().any(|d| d == device)
                    && r.playbooks.iter().any(|p| p == "clock_drift")
            });
        if let Some(id) = self.open_clock(device) {
            if chrony || (w.off_since == 0 && w.unsync_since == 0) {
                self.say_clock(device, None, now_ms);
            } else if let Some(r) = self.incidents.get_mut(&id) {
                // still so: it is not "no longer reported"
                r.unheard = Default::default();
            }
            return Vec::new();
        }
        if chrony || !(off || unsync) {
            return Vec::new();
        }
        if off && self.most_are_off_by(w.offset_ms, now_ms) {
            if self.open_clock(SERVER).is_some() {
                return Vec::new();
            }
            let m = "most devices differ from Kora's clock by the same amount: check the \
                     server's clock, or their time source";
            return self.say_clock(SERVER, Some(m), now_ms);
        }
        let m = match (off, w.offset_ms < 0) {
            (true, true) => "the clock is more than 2 minutes slow",
            (true, false) => "the clock is more than 2 minutes fast",
            (false, _) => {
                "the clock has not been synchronized for 15 minutes and how far off it is is not known"
            }
        };
        self.say_clock(device, Some(m), now_ms)
    }
}
