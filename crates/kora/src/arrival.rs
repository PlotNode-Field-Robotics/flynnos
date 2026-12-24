//! What arrives from a Tentacle is scrubbed again (FT-1378), by the
//! scrubber the Tentacle used, before Kora stores or judges it: an older
//! Tentacle knows fewer rules, and it sent unit and container names as they
//! were. Names go through [`kora_core::names`], so an ordinary one stays as
//! it is, and so do the fingerprints the device made.
//!
//! A private name from an older Tentacle gets Kora's tag, and the device's
//! own tag once it is updated: the two do not agree (only the device has
//! its secret), so such a unit shows as a new one once.
//!
//! Left alone: the Tentacle's own check answers and planned-work field (made
//! by its code from names it had cleaned) and numbers.

use kora_core::names::{TAG_LEN, clean_name};
use kora_core::reality::UnitReport;
use kora_core::wire::{MAX_FIELD_VALUE, MAX_MESSAGE, safe_arg};
use kora_core::{Event, Heartbeat, Scrubber, WouldHave};

pub(crate) struct Arrival<'a> {
    pub key: &'a [u8],
}

/// The names of one item: those cleaned (old, new) and those kept that the
/// text rules would take for something else (`user@1000.service` reads as an
/// e-mail address).
#[derive(Default)]
struct Names {
    changed: Vec<(String, String)>,
    kept: Vec<String>,
}

impl Arrival<'_> {
    fn name(&self, name: &mut Option<String>, names: &mut Names) {
        let Some(n) = name else {
            return;
        };
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, self.key);
        let tag = |v: &str| {
            let t = ring::hmac::sign(&key, v.as_bytes());
            crate::batch::hex(&t.as_ref()[..TAG_LEN / 2])
        };
        match clean_name(n, tag) {
            Some(clean) => {
                names.changed.push((n.clone(), clean.clone()));
                *n = clean;
            }
            None => {
                let stem = n.rsplit_once('.').map_or(n.as_str(), |(stem, _)| stem);
                for v in [n.as_str(), stem] {
                    if !v.is_empty() && Scrubber::new().clean(v) != v {
                        names.kept.push(v.to_string());
                    }
                }
            }
        }
    }

    pub(crate) fn event(&self, e: &mut Event) {
        let mut names = Names::default();
        self.name(&mut e.unit, &mut names);
        self.name(&mut e.container, &mut names);
        self.text(&mut e.message, &names, MAX_MESSAGE);
        for (k, v) in &mut e.fields {
            let own = k == kora_core::reality::FIELD_CHECKS
                || k == kora_core::planned::FIELD_PLANNED
                || v.bytes().all(|b| b.is_ascii_digit() || b == b'-');
            if !own {
                self.text(v, &names, MAX_FIELD_VALUE);
            }
        }
    }

    pub(crate) fn would_have(&self, w: &mut WouldHave) {
        let mut names = Names::default();
        self.name(&mut w.trigger.unit, &mut names);
        self.name(&mut w.trigger.container, &mut names);
        self.text(&mut w.trigger.message, &names, MAX_MESSAGE);
        self.text(&mut w.explain, &names, MAX_MESSAGE);
        self.text(&mut w.expected, &names, MAX_MESSAGE);
        for t in w.notes.iter_mut().chain(w.blocked.iter_mut()) {
            self.text(t, &names, MAX_MESSAGE);
        }
        // keys, checks and targets change only where a changed name stands
        for (old, new) in &names.changed {
            w.key = w.key.replace(old, new);
            for p in &mut w.preconditions {
                p.check = p.check.replace(old, new);
            }
            for a in w.actions.iter_mut().flat_map(|s| s.args.iter_mut()) {
                if a == old {
                    *a = if safe_arg(new) {
                        new.clone()
                    } else {
                        "<blocked>".to_string()
                    };
                }
            }
        }
    }

    /// A heartbeat: the collectors' errors scrubbed, and no unit or
    /// container name the scrubber would change. A Tentacle leaves those out
    /// itself, so a list that holds one is not to be trusted: the unit list
    /// is then dropped whole (Kora knows nothing about its units), and a
    /// state report loses those rows.
    pub(crate) fn heartbeat(&self, h: &mut Heartbeat) {
        for c in h.collectors.values_mut() {
            if let Some(e) = &mut c.error {
                self.text(e, &Names::default(), MAX_MESSAGE);
            }
        }
        let ordinary = |n: &String| {
            let mut name = Some(n.clone());
            self.name(&mut name, &mut Names::default());
            name.as_deref() == Some(n.as_str())
        };
        let private = |u: &UnitReport| u.names.iter().flatten().any(|n| !ordinary(n));
        if h.units.as_ref().is_some_and(private) {
            h.units = None;
        }
        let Some(state) = &mut h.state else {
            return;
        };
        if state.installed.as_ref().is_some_and(private) {
            state.installed = None;
        }
        if let Some(list) = state.units.as_mut().and_then(|s| s.items.as_mut()) {
            list.retain(ordinary);
        }
        state.oneshot.retain(ordinary);
        if let Some(list) = state.containers.as_mut().and_then(|s| s.items.as_mut()) {
            list.retain(|c| ordinary(&c.name));
        }
    }

    /// Scrub `s`, with the cleaned names in place of the old ones and the kept
    /// names held out of the way.
    fn text(&self, s: &mut String, names: &Names, max: usize) {
        if s.is_empty() {
            return;
        }
        let mut t = s.clone();
        for (old, new) in &names.changed {
            t = t.replace(old.as_str(), new);
        }
        // other unit names the text holds (`sync@tty1.service`): cleaned as
        // names, and an ordinary one is not read as an e-mail address
        let mut kept = names.kept.clone();
        for unit in units_in(&t) {
            let mut name = Some(unit.clone());
            let mut found = Names::default();
            self.name(&mut name, &mut found);
            match found.changed.pop() {
                Some((old, new)) => t = t.replace(&old, &new),
                None => kept.push(unit),
            }
        }
        let held: Vec<(String, &String)> = kept
            .iter()
            .enumerate()
            .map(|(i, name)| (format!("kora-name-{i}-"), name))
            .collect();
        for (mark, name) in &held {
            t = t.replace(name.as_str(), mark);
        }
        t = Scrubber::new().clean(&t);
        for (mark, name) in &held {
            t = t.replace(mark, name);
        }
        if t.len() > max {
            let mut end = max;
            while !t.is_char_boundary(end) {
                end -= 1;
            }
            t.truncate(end);
        }
        *s = t;
    }
}

/// Most unit names looked at in one text.
const MAX_UNITS_IN_TEXT: usize = 32;

/// The instantiated unit names written in a text, longest first.
fn units_in(t: &str) -> Vec<String> {
    let mut found: Vec<String> = t
        .split(|c: char| !(c.is_ascii_alphanumeric() || "._-@:\\".contains(c)))
        .map(|w| w.trim_end_matches(['.', ':']))
        .filter(|w| {
            w.contains('@')
                && [
                    ".service", ".socket", ".timer", ".mount", ".scope", ".device",
                ]
                .iter()
                .any(|s| w.ends_with(s))
        })
        .map(str::to_string)
        .collect();
    found.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    found.dedup();
    found.truncate(MAX_UNITS_IN_TEXT);
    found
}
