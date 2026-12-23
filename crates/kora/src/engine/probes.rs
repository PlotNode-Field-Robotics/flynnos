//! What a device's own probes say about a line, before it is planned for
//! (FT-1864). Server only; report only.
//!
//! **Boot.** A board without a set clock always jumps when it first syncs, so
//! a clock jump in the first [`BOOT_QUIET_MS`] after a boot says nothing. The
//! boot time is Kora's receive time less the heartbeat's uptime: the device's
//! clock, which has just moved, is not used.
//!
//! **DNS.** A `dns probe failed` line is held until the network sample of the
//! same poll says more. DNS is blamed only when that sample's gateway probe
//! answered, for [`DNS_FAIL_SAMPLES`] samples in a row. A sleepy or probeless
//! device (a Mac has no gateway probe at all) needs only the samples. When
//! the gateway and DNS both fail for [`GATEWAY_DOWN_SAMPLES`] samples, that is
//! its own incident, so a failing gateway is still said.

use super::*;

/// A clock jump this soon after a boot is the first time sync.
pub(super) const BOOT_QUIET_MS: i64 = 10 * 60 * 1000;
/// The boot time is only as exact as one heartbeat's delivery.
const BOOT_SLACK_MS: i64 = 2 * 60 * 1000;
const DNS_FAIL_SAMPLES: u32 = 2;
/// About ten minutes of the Tentacle's two minute poll.
const GATEWAY_DOWN_SAMPLES: u32 = 5;
/// Samples further apart than this are not "in a row".
const SAMPLE_GAP_MS: i64 = 30 * 60 * 1000;
/// Most held lines, held device copies and released lines, per device.
const MAX_HELD: usize = 16;
const DNS_PLAYBOOK: &str = "dns_failing";
const CLOCK_PLAYBOOK: &str = "clock_jump";
/// The fingerprint prefix of the gateway incident.
pub(super) const GATEWAY_PREFIX: &str = "gateway:";

/// A device's present boot, on Kora's clock.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Boot {
    #[serde(default)]
    boot_ms: i64,
    #[serde(default)]
    uptime_s: u64,
    #[serde(default)]
    seq: u64,
}

/// What a device's network probes said lately.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct NetWatch {
    /// It has a gateway probe.
    #[serde(default)]
    probed: bool,
    /// The newest sample's time.
    #[serde(default)]
    at_ms: i64,
    /// Samples in a row with DNS failing and the gateway answering.
    #[serde(default)]
    fails: u32,
    /// Samples in a row with both failing.
    #[serde(default)]
    both: u32,
    /// Failure lines waiting, by name.
    #[serde(default)]
    held: BTreeMap<String, Event>,
    /// The device's own suggestions for those lines.
    #[serde(default)]
    copies: Vec<WouldHave>,
    /// Lines released to the planner (fingerprint, time).
    #[serde(default)]
    released: Vec<(String, i64)>,
}

impl NetWatch {
    fn blamed(&self) -> bool {
        self.fails >= DNS_FAIL_SAMPLES
    }

    fn holds(&self, fingerprint: &str) -> bool {
        self.held.values().any(|e| e.fingerprint == fingerprint)
    }
}

impl Engine {
    /// The newest heartbeat of a device says how long it has been up.
    pub fn note_boot(&mut self, device: &str, uptime_s: u64, seq: u64, now_ms: i64) {
        // 0: the Tentacle could not read it
        if uptime_s == 0 {
            return;
        }
        let up_ms = i64::try_from(uptime_s)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        let mut boot_ms = now_ms.saturating_sub(up_ms);
        // the same boot: a heartbeat delivered late only makes it look later
        if let Some(b) = self.boots.get(device)
            && uptime_s >= b.uptime_s
            && seq > b.seq
        {
            boot_ms = boot_ms.min(b.boot_ms);
        }
        self.boots.insert(
            device.to_string(),
            Boot {
                boot_ms,
                uptime_s,
                seq,
            },
        );
    }

    fn just_booted(&self, device: &str, time_ms: i64) -> bool {
        self.boots.get(device).is_some_and(|b| {
            (-BOOT_SLACK_MS..=BOOT_QUIET_MS).contains(&time_ms.saturating_sub(b.boot_ms))
        })
    }

    /// The outcome of a line the probes answer for. `None`: plan it as usual.
    pub(super) fn probe_gate(&mut self, e: &Event, now_ms: i64) -> Option<Outcome> {
        if self.just_booted(&e.device, e.time_ms)
            && self.planner.matching(e, &PlanContext::default()) == [CLOCK_PLAYBOOK]
        {
            return Some(Outcome::default());
        }
        if e.source != Source::Network {
            return None;
        }
        if e.field("sample") == Some("network") {
            return Some(self.network_sample(e, now_ms));
        }
        let name = e.field("name")?;
        if e.message.starts_with("dns resolves ") {
            if let Some(n) = self.net.get_mut(&e.device)
                && let Some(old) = n.held.remove(name)
            {
                n.copies
                    .retain(|c| c.trigger.fingerprint != old.fingerprint);
            }
            return None;
        }
        if !e.message.starts_with("dns probe failed") {
            return None;
        }
        let n = self.net.entry(e.device.clone()).or_default();
        if n.blamed() {
            return None;
        }
        // the first line is kept: the device's own suggestion is for it
        if n.held.len() < MAX_HELD {
            n.held.entry(name.to_string()).or_insert_with(|| e.clone());
        }
        Some(Outcome::default())
    }

    /// A device's own `dns_failing` or `clock_jump` suggestion that Kora does
    /// not (or not yet) agree with. True: she has dealt with it.
    pub(super) fn probe_holds_copy(&mut self, p: &WouldHave) -> bool {
        if p.playbook == CLOCK_PLAYBOOK {
            return self.just_booted(&p.device, p.trigger.time_ms);
        }
        if p.playbook != DNS_PLAYBOOK {
            return false;
        }
        // a device that sends no samples or names is taken at its word
        let Some(n) = self.net.get_mut(&p.device) else {
            return false;
        };
        if n.holds(&p.trigger.fingerprint) {
            if n.copies.len() < MAX_HELD {
                n.copies.push(p.clone());
            }
            return true;
        }
        let released = n
            .released
            .iter()
            .any(|(f, t)| *f == p.trigger.fingerprint && *t == p.trigger.time_ms);
        !n.blamed() && !released
    }

    fn network_sample(&mut self, e: &Event, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
        let gateway = e.field("gateway_ok");
        let dns_failed = e.field("dns_ok") == Some("false");
        let n = self.net.entry(e.device.clone()).or_default();
        if e.time_ms < n.at_ms {
            return out;
        }
        if e.time_ms - n.at_ms > SAMPLE_GAP_MS {
            n.fails = 0;
            n.both = 0;
        }
        n.at_ms = e.time_ms;
        n.probed |= gateway.is_some();
        let gateway_ok = gateway == Some("true") || !n.probed;
        let mut release = Vec::new();
        let mut copies = Vec::new();
        let mut down = false;
        if !dns_failed {
            n.fails = 0;
            n.both = 0;
            n.held.clear();
            n.copies.clear();
        } else if gateway_ok {
            n.both = 0;
            n.fails = n.fails.saturating_add(1);
            if n.blamed() {
                release = std::mem::take(&mut n.held).into_values().collect();
                copies = std::mem::take(&mut n.copies);
                n.released
                    .extend(release.iter().map(|h| (h.fingerprint.clone(), h.time_ms)));
                let over = n.released.len().saturating_sub(MAX_HELD);
                n.released.drain(..over);
            }
        } else {
            n.fails = 0;
            n.both = n.both.saturating_add(1);
            down = n.both >= GATEWAY_DOWN_SAMPLES;
        }
        for held in release {
            let one = self.process(&held, now_ms);
            out.plans.extend(one.plans);
            out.touched.extend(one.touched);
        }
        for copy in copies {
            self.take_tentacle_plan(copy, now_ms);
        }
        let fingerprint = format!("{GATEWAY_PREFIX}{}", e.device);
        if down {
            out.touched
                .extend(self.open_gateway(&fingerprint, e, now_ms));
        } else if gateway == Some("true") {
            for r in self.incidents.values_mut() {
                if r.is_open() && r.fingerprint == fingerprint {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = e.time_ms.max(r.opened_ms);
                    self.dirty.insert(r.id.clone());
                }
            }
        }
        out
    }

    /// One incident while the gateway stays away: a ticket (in warn mode, the
    /// would-be one), no playbook and so no step.
    fn open_gateway(&mut self, fingerprint: &str, e: &Event, now_ms: i64) -> Option<String> {
        if self
            .incidents
            .values()
            .any(|r| r.fingerprint == fingerprint && r.is_open())
        {
            return None;
        }
        let id = hash::id("ginc-", &[fingerprint, &now_ms.to_string()]);
        let message = "the default gateway does not answer and DNS lookups fail";
        let rec = IncidentRecord {
            id: id.clone(),
            fingerprint: fingerprint.to_string(),
            kind: IncidentKind::Events,
            devices: vec![e.device.clone()],
            title: format!("{}: {message}", e.device),
            urgency: Urgency::High,
            severity: Severity::Critical,
            opened_ms: e.time_ms,
            last_ms: e.time_ms,
            closed_ms: None,
            count: 1,
            cause: Cause {
                fingerprint: fingerprint.to_string(),
                node: None,
                message: message.to_string(),
                suspect: Some("router, switch or cable".into()),
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            unheard: Default::default(),
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }
}
