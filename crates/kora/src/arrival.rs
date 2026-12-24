//! What arrives from a Tentacle is scrubbed again (FT-1378), by the
//! scrubber the Tentacle used, before Kora stores or judges it: an older
//! Tentacle knows fewer rules, and it sent unit and container names as they
//! were. Names go through [`kora_core::names`], so an ordinary one stays as
//! it is, and so do the fingerprints the device made.
//!
//! Left alone: the Tentacle's own check answers and planned-work field (made
//! by its code from names it had cleaned), numbers, and the state report
//! (judged, never kept, and matched only against names the scrubber leaves).

use std::path::Path;

use kora_core::names::{TAG_LEN, clean_name};
use kora_core::wire::{MAX_FIELD_VALUE, MAX_MESSAGE, safe_arg};
use kora_core::{Event, Heartbeat, Scrubber, WouldHave};
use ring::rand::SecureRandom;

use crate::files;

/// The key file of the tags on names Kora has to clean itself.
const KEY_FILE: &str = "names.key";

/// The secret behind the tag of a name: read from Kora's folder, or made
/// there. If it cannot be kept it lasts until the restart.
pub(crate) fn name_key(dir: &Path) -> Vec<u8> {
    let path = dir.join(KEY_FILE);
    if let Ok(key) = files::read_capped(&path, 64)
        && key.len() == 32
    {
        return key;
    }
    let mut key = vec![0u8; 32];
    // on the OS random source failing the tag is still a tag
    let _ = ring::rand::SystemRandom::new().fill(&mut key);
    let _ = files::write_atomic(&path, &key);
    key
}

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
        text(&mut e.message, &names, MAX_MESSAGE);
        for (k, v) in &mut e.fields {
            let own = k == kora_core::reality::FIELD_CHECKS
                || k == kora_core::planned::FIELD_PLANNED
                || v.bytes().all(|b| b.is_ascii_digit() || b == b'-');
            if !own {
                text(v, &names, MAX_FIELD_VALUE);
            }
        }
    }

    pub(crate) fn would_have(&self, w: &mut WouldHave) {
        let mut names = Names::default();
        self.name(&mut w.trigger.unit, &mut names);
        self.name(&mut w.trigger.container, &mut names);
        text(&mut w.trigger.message, &names, MAX_MESSAGE);
        text(&mut w.explain, &names, MAX_MESSAGE);
        text(&mut w.expected, &names, MAX_MESSAGE);
        for t in w.notes.iter_mut().chain(w.blocked.iter_mut()) {
            text(t, &names, MAX_MESSAGE);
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

    /// The copy of a heartbeat that is stored: the collectors' errors
    /// scrubbed, and no unit name the scrubber would change.
    pub(crate) fn stored_heartbeat(&self, h: &mut Heartbeat) {
        for c in h.collectors.values_mut() {
            if let Some(e) = &mut c.error {
                text(e, &Names::default(), MAX_MESSAGE);
            }
        }
        if let Some(list) = h.units.as_mut().and_then(|u| u.names.as_mut()) {
            list.retain(|n| {
                let mut name = Some(n.clone());
                self.name(&mut name, &mut Names::default());
                name.as_deref() == Some(n.as_str())
            });
        }
    }
}

/// Scrub `s`, with the cleaned names in place of the old ones and the kept
/// names held out of the way.
fn text(s: &mut String, names: &Names, max: usize) {
    if s.is_empty() {
        return;
    }
    let mut t = s.clone();
    for (old, new) in &names.changed {
        t = t.replace(old.as_str(), new);
    }
    let held: Vec<(String, &String)> = names
        .kept
        .iter()
        .enumerate()
        .map(|(i, name)| (format!("kora-name-{i}"), name))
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
