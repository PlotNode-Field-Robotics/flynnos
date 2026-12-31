//! What a device's own probes say about a line, before it is planned for
//! (FT-1864). Server only; report only.
//!
//! **Boot.** A board without a set clock always jumps when it first syncs, so
//! a clock jump in the first [`BOOT_QUIET_MS`] after a boot says nothing. The
//! boot time is Kora's receive time less the heartbeat's uptime: the device's
//! clock, which has just moved, is not used.
//!
//! **DNS.** A `dns probe failed` line is held until the network sample of the
//! same poll says more. `dns_failing` (whose text says the gateway answers) is
//! raised only after [`DNS_FAIL_SAMPLES`] samples in a row with DNS failing
//! and the gateway answering. A device with no gateway probe (a Mac) needs
//! only the samples. Two things are never held back:
//!
//! - DNS failing on several devices at once: the held lines go through, so the
//!   cross-device "router or DNS down" incident is raised.
//! - DNS failing in [`NO_NAMES_SAMPLES`] samples in a row that raised no
//!   `dns_failing`, whatever the gateway did: an incident of its own, open
//!   until a sample resolves again (or, like any, the device goes quiet).

use super::*;

/// A clock jump this soon after a boot is the first time sync.
pub(super) const BOOT_QUIET_MS: i64 = 10 * 60 * 1000;
/// The boot time is only as exact as one heartbeat's delivery.
const BOOT_SLACK_MS: i64 = 2 * 60 * 1000;
const DNS_FAIL_SAMPLES: u32 = 2;
/// About ten minutes of the Tentacle's two minute poll.
const NO_NAMES_SAMPLES: u32 = 5;
/// A sample older than this is a replay of a time that may be over.
const FRESH_MS: i64 = 10 * 60 * 1000;
/// Samples further apart than this are not "in a row".
const SAMPLE_GAP_MS: i64 = 30 * 60 * 1000;
/// Most held lines, held device copies and released lines, per device.
const MAX_HELD: usize = 16;
const DNS_PLAYBOOK: &str = "dns_failing";
const CLOCK_PLAYBOOK: &str = "clock_jump";
/// The fingerprint prefix of the "no name resolves" incident.
const NO_NAMES_PREFIX: &str = "nonames:";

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
    /// Samples in a row with DNS failing, whatever the gateway did.
    #[serde(default)]
    down: u32,
    /// The gateway did not answer in any of those.
    #[serde(default)]
    gateway_down: bool,
    /// When `dns_failing` was last raised in this run, or 0.
    #[serde(default)]
    raised_ms: i64,
    /// Failure lines waiting, by name.
    #[serde(default)]
    held: BTreeMap<String, Event>,
    /// When DNS was last seen failing here: only to tell whether a held
    /// line's outage is near another device's failure.
    #[serde(default)]
    failing_ms: i64,
    /// The device's own suggestions for those lines.
    #[serde(default)]
    copies: Vec<WouldHave>,
    /// Lines released to the planner (fingerprint, time).
    #[serde(default)]
    released: Vec<(String, i64)>,
}

impl NetWatch {
    fn blamed(&self) -> bool {
        self.raised_ms != 0 || self.fails >= DNS_FAIL_SAMPLES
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
        let others = self.failing_elsewhere(&e.device, e.time_ms);
        let n = self.net.entry(e.device.clone()).or_default();
        n.failing_ms = n.failing_ms.max(e.time_ms);
        if n.blamed() {
            n.raised_ms = e.time_ms;
            return None;
        }
        if !others.is_empty() && others.len() + 1 >= self.cfg.cross_min_devices.max(2) {
            // not one device's blip: the router or the resolver, for all
            n.raised_ms = e.time_ms;
            let mut out = Outcome::default();
            self.release(&e.device, now_ms, &mut out);
            for device in others {
                self.release(&device, now_ms, &mut out);
                // still failing since its line: as near as when last seen
                let at = self.net.get(&device).map_or(0, |n| n.failing_ms);
                if let Some(c) = self.cross.get_mut(DNS_PLAYBOOK) {
                    c.devices.entry(device).and_modify(|t| *t = (*t).max(at));
                }
            }
            let one = self.process(e, now_ms);
            out.plans.extend(one.plans);
            out.touched.extend(one.touched);
            return Some(out);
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

    /// The other devices whose DNS failed within the grouping window of `t`.
    fn failing_elsewhere(&self, device: &str, t: i64) -> BTreeSet<String> {
        let window = self.cfg.window_ms;
        let near = |at: i64| t.saturating_sub(at).saturating_abs() <= window;
        let held = self
            .net
            .iter()
            .filter(|(_, n)| !n.held.is_empty() && near(n.failing_ms))
            .map(|(d, _)| d);
        let said = self
            .cross
            .get(DNS_PLAYBOOK)
            .into_iter()
            .flat_map(|c| &c.devices)
            .filter(|(_, at)| near(**at))
            .map(|(d, _)| d);
        held.chain(said).filter(|d| *d != device).cloned().collect()
    }

    /// Plan for a device's held lines and take its held suggestions.
    fn release(&mut self, device: &str, now_ms: i64, out: &mut Outcome) {
        let Some(n) = self.net.get_mut(device) else {
            return;
        };
        if n.held.is_empty() {
            return;
        }
        n.raised_ms = n.held.values().map(|h| h.time_ms).max().unwrap_or(n.at_ms);
        let held: Vec<Event> = std::mem::take(&mut n.held).into_values().collect();
        let copies = std::mem::take(&mut n.copies);
        n.released
            .extend(held.iter().map(|h| (h.fingerprint.clone(), h.time_ms)));
        let over = n.released.len().saturating_sub(MAX_HELD);
        n.released.drain(..over);
        for line in held {
            let one = self.process(&line, now_ms);
            out.plans.extend(one.plans);
            out.touched.extend(one.touched);
        }
        for copy in copies {
            self.take_tentacle_plan(copy, now_ms);
        }
    }

    fn network_sample(&mut self, e: &Event, now_ms: i64) -> Outcome {
        let mut out = Outcome::default();
        let gateway = e.field("gateway_ok");
        let dns = e.field("dns_ok");
        let fingerprint = format!("{NO_NAMES_PREFIX}{}", e.device);
        let n = self.net.entry(e.device.clone()).or_default();
        if e.time_ms < n.at_ms {
            return out;
        }
        if e.time_ms - n.at_ms > SAMPLE_GAP_MS {
            n.fails = 0;
            n.down = 0;
        }
        // (the line of a poll is read before its sample)
        if e.time_ms.saturating_sub(n.raised_ms) > SAMPLE_GAP_MS && n.down == 0 {
            n.raised_ms = 0;
        }
        n.at_ms = e.time_ms;
        if dns == Some("true") {
            n.probed |= gateway.is_some();
            n.fails = 0;
            n.down = 0;
            n.raised_ms = 0;
            n.held.clear();
            n.copies.clear();
            for r in self.incidents.values_mut() {
                if r.is_open() && r.fingerprint == fingerprint {
                    r.closed_ms = Some(now_ms);
                    r.last_ms = e.time_ms.max(r.opened_ms);
                    self.dirty.insert(r.id.clone());
                }
            }
            return out;
        }
        // no name is probed, or a device that has a gateway probe has no
        // default route now: no network, nothing to say about it
        if dns != Some("false") || (gateway.is_none() && n.probed) {
            return out;
        }
        n.probed |= gateway.is_some();
        n.failing_ms = n.failing_ms.max(e.time_ms);
        n.gateway_down = (n.down == 0 || n.gateway_down) && gateway == Some("false");
        n.down = n.down.saturating_add(1);
        if gateway == Some("false") {
            n.fails = 0;
        } else {
            n.fails = n.fails.saturating_add(1);
        }
        if n.blamed() {
            self.release(&e.device, now_ms, &mut out);
        }
        out.touched.extend(self.no_names(&fingerprint, e, now_ms));
        out
    }

    /// The one incident of a device that resolves no name: opened after
    /// [`NO_NAMES_SAMPLES`] failed samples, kept current by each one after.
    /// A ticket (in warn mode, the would-be one), no playbook and so no step.
    fn no_names(&mut self, fingerprint: &str, e: &Event, now_ms: i64) -> Option<String> {
        if let Some(r) = self
            .incidents
            .values_mut()
            .find(|r| r.fingerprint == fingerprint && r.is_open())
        {
            r.last_ms = r.last_ms.max(e.time_ms);
            r.count = r.count.saturating_add(1);
            self.dirty.insert(r.id.clone());
            return None;
        }
        let n = self.net.get(&e.device)?;
        if n.raised_ms != 0
            || n.down < NO_NAMES_SAMPLES
            || now_ms.saturating_sub(e.time_ms) > FRESH_MS
        {
            return None;
        }
        let (message, suspect) = if n.gateway_down {
            (
                "DNS lookups keep failing and the default gateway does not answer",
                "router, switch or cable",
            )
        } else {
            ("DNS lookups keep failing", "DNS server or network")
        };
        let id = hash::id("ninc-", &[fingerprint, &now_ms.to_string()]);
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
                suspect: Some(suspect.into()),
            },
            events: Vec::new(),
            playbooks: Vec::new(),
            would_haves: Vec::new(),
            cross: None,
            ticket: None,
            alerted_ms: None,
            reopens: 0,
            returned_ms: Vec::new(),
            unheard: Default::default(),
            units: Default::default(),
        };
        self.incidents.insert(id.clone(), rec);
        self.dirty.insert(id.clone());
        Some(id)
    }
}
