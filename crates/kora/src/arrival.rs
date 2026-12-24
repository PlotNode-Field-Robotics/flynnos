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
//! The lists of unit names (the heartbeat's, and the installed unit files of
//! a state report) keep their other names, and a private one is held by its
//! tagged form. A list is judged when it differs from the last one that
//! device sent; the same one again costs a comparison.
//!
//! Left alone: the Tentacle's own check answers and planned-work field (made
//! by its code from names it had cleaned), numbers, and the rest of a state
//! report (active units, containers, mounts), which is matched against the
//! dependency map and not kept.
//!
//! The work for names is bounded per batch, the unit and container fields and
//! the lists apart from the words of message text ([`MAX_NAME_COST`],
//! [`MAX_WORD_COST`]): a name past its share is hidden without being judged,
//! and Kora's log says so.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use kora_core::names::{SUFFIXES, TAG_LEN, clean_name, hidden_name, name_cost};
use kora_core::reality::{MAX_UNITS, UnitReport};
use kora_core::scrub::on_short_seat;
use kora_core::wire::{MAX_FIELD_VALUE, MAX_ID, MAX_MESSAGE, safe_arg};
use kora_core::{Event, Heartbeat, Scrubber, WouldHave};

/// Most scrubber runs one batch spends on unit and container fields and on
/// lists. A full unit list takes about a third of it.
const MAX_NAME_COST: usize = 20_000;

/// The same for unit names written in text. Log lines are anyone's words, so
/// they have their own share.
const MAX_WORD_COST: usize = 5_000;

/// Most scrubber runs handed over in one piece: a few milliseconds, so one
/// batch does not hold the scrubbing thread.
const TRIP_COST: usize = 256;

/// Old names and what took their place.
type Renames = Vec<(String, String)>;

/// Per device and list (`true`: installed unit files), the last one judged
/// and what was renamed in it.
pub(crate) type ListCache = Mutex<BTreeMap<(String, bool), (Vec<String>, Renames)>>;

/// What was renamed in one heartbeat's lists.
#[derive(Default)]
pub(crate) struct Lists {
    pub units: Renames,
    pub installed: Renames,
}

pub(crate) struct Arrival<'a> {
    key: &'a [u8],
    /// Names judged in this batch: a unit is named by many events, and
    /// judging one runs the scrubber several times.
    judged: RefCell<HashMap<String, Judged>>,
    /// Scrubber runs spent on fields and lists, and on words of text.
    spent: Share,
    spent_words: Share,
    lists: &'a ListCache,
}

fn tag(key: &[u8], v: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let t = ring::hmac::sign(&key, v.as_bytes());
    crate::batch::hex(&t.as_ref()[..TAG_LEN / 2])
}

/// What the scrubber makes of the name `n`.
fn judge_name(key: &[u8], n: &str) -> Judged {
    let clean = clean_name(n, |v| tag(key, v));
    let mut kept = Vec::new();
    if clean.is_none() {
        let suffix = SUFFIXES.iter().find(|s| n.ends_with(**s)).copied();
        let stem = &n[..n.len() - suffix.map_or(0, str::len)];
        if shieldable(stem) {
            for v in [n, stem] {
                if !v.is_empty() && Scrubber::new().clean(v) != v {
                    kept.push(v.to_string());
                }
            }
        }
    }
    Judged { clean, kept }
}

/// One share of the work for names.
#[derive(Default)]
struct Share {
    spent: Cell<usize>,
    out: Cell<bool>,
}

impl Share {
    fn take(&self, cost: usize, max: usize) -> bool {
        let spent = self.spent.get().saturating_add(cost);
        if spent > max {
            self.out.set(true);
            return false;
        }
        self.spent.set(spent);
        true
    }
}

/// What the scrubber makes of one name.
#[derive(Clone)]
struct Judged {
    clean: Option<String>,
    kept: Vec<String>,
}

/// The names of one item: those cleaned (old, new) and those kept that the
/// text rules would take for something else (`user@1000.service` reads as an
/// e-mail address).
#[derive(Default)]
struct Names {
    changed: Vec<(String, String)>,
    kept: Vec<String>,
}

impl<'a> Arrival<'a> {
    pub(crate) fn new(key: &'a [u8], lists: &'a ListCache) -> Arrival<'a> {
        Arrival {
            key,
            judged: RefCell::default(),
            spent: Share::default(),
            spent_words: Share::default(),
            lists,
        }
    }

    fn tag(&self, v: &str) -> String {
        tag(self.key, v)
    }

    /// What ran out in this batch, for the log.
    pub(crate) fn ran_out(&self) -> Option<&'static str> {
        match (self.spent.out.get(), self.spent_words.out.get()) {
            (false, false) => None,
            (true, false) => Some("unit and container names or lists"),
            (false, true) => Some("names in message text"),
            (true, true) => Some("unit and container names or lists, and names in message text"),
        }
    }

    /// Judge the names (`word`: found in text) not judged yet, as far as
    /// their share goes: many to one hand-over, not a wait in the queue for
    /// each scrubber run.
    fn judge_all<'n>(&self, names: impl Iterator<Item = &'n str>, word: bool) {
        let (share, max) = if word {
            (&self.spent_words, MAX_WORD_COST)
        } else {
            (&self.spent, MAX_NAME_COST)
        };
        let mut piece: Vec<String> = Vec::new();
        let mut taken: HashSet<&str> = HashSet::new();
        let mut cost = 0;
        for n in names {
            if self.judged.borrow().contains_key(n) || taken.contains(n) {
                continue;
            }
            let price = name_cost(n);
            if !share.take(price, max) {
                continue;
            }
            taken.insert(n);
            piece.push(n.to_string());
            cost += price;
            if cost >= TRIP_COST {
                self.hand_over(std::mem::take(&mut piece));
                cost = 0;
            }
        }
        if !piece.is_empty() {
            self.hand_over(piece);
        }
    }

    fn hand_over(&self, names: Vec<String>) {
        let key = self.key.to_vec();
        let judged = on_short_seat(move || {
            names
                .into_iter()
                .map(|n| {
                    let j = judge_name(&key, &n);
                    (n, j)
                })
                .collect::<Vec<_>>()
        });
        self.judged.borrow_mut().extend(judged);
    }

    /// The unit and container names of a batch's events and suggestions,
    /// judged together.
    pub(crate) fn fields(&self, events: &[Event], would_haves: &[WouldHave]) {
        let of_events = events.iter().flat_map(|e| [&e.unit, &e.container]);
        let of_plans = would_haves
            .iter()
            .flat_map(|w| [&w.trigger.unit, &w.trigger.container]);
        self.judge_all(
            of_events.chain(of_plans).filter_map(|n| n.as_deref()),
            false,
        );
    }

    /// Judge a name, or `None` when its share is spent.
    fn try_judge(&self, n: &str, word: bool) -> Option<Judged> {
        self.judge_all(std::iter::once(n), word);
        self.judged.borrow().get(n).cloned()
    }

    fn judge(&self, n: &str, word: bool) -> Judged {
        self.try_judge(n, word).unwrap_or_else(|| Judged {
            clean: Some(hidden_name(n, |v| self.tag(v))),
            kept: Vec::new(),
        })
    }

    fn name(&self, name: &mut Option<String>, names: &mut Names) {
        let Some(n) = name else {
            return;
        };
        let j = self.judge(n, false);
        names.kept.extend(j.kept);
        if let Some(clean) = j.clean {
            names.changed.push((n.clone(), clean.clone()));
            *n = clean;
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
            w.key = replace_name(&w.key, old, new);
            for p in &mut w.preconditions {
                p.check = replace_name(&p.check, old, new);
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

    /// A heartbeat: the collectors' errors scrubbed, and what is to be
    /// renamed in its lists once they are held. The lists themselves stay as
    /// sent, for their digests to be checked. One over the cap, or past the
    /// batch's share, is dropped (Kora then does not know it).
    pub(crate) fn heartbeat(&self, device: &str, h: &mut Heartbeat) -> Lists {
        for c in h.collectors.values_mut() {
            if let Some(e) = &mut c.error {
                self.text(e, &Names::default(), MAX_MESSAGE);
            }
        }
        Lists {
            units: self.list(device, false, &mut h.units),
            installed: match &mut h.state {
                Some(state) => self.list(device, true, &mut state.installed),
                None => Vec::new(),
            },
        }
    }

    fn list(&self, device: &str, installed: bool, report: &mut Option<UnitReport>) -> Renames {
        let Some(names) = report.as_ref().and_then(|u| u.names.as_ref()) else {
            return Vec::new();
        };
        if names.len() > MAX_UNITS {
            *report = None;
            return Vec::new();
        }
        let key = (device.to_string(), installed);
        let cache = || self.lists.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((sent, renames)) = cache().get(&key)
            && sent == names
        {
            return renames.clone();
        }
        self.judge_all(names.iter().map(String::as_str), false);
        let mut renames = Vec::new();
        for n in names {
            let Some(j) = self.try_judge(n, false) else {
                *report = None;
                return Vec::new();
            };
            if let Some(clean) = j.clean {
                renames.push((n.clone(), clean));
            }
        }
        cache().insert(key, (names.clone(), renames.clone()));
        renames
    }

    /// Scrub `s`, with the cleaned names in place of the old ones and the kept
    /// names held out of the way.
    fn text(&self, s: &mut String, names: &Names, max: usize) {
        if s.is_empty() {
            return;
        }
        let mut t = s.clone();
        for (old, new) in &names.changed {
            t = replace_name(&t, old, new);
        }
        let mut kept = names.kept.clone();
        let t = self.unit_words(&t, &mut kept);
        let mut t = t;
        for (i, name) in kept.iter().enumerate().take(names.kept.len()) {
            t = t.replace(name.as_str(), &mark(i));
        }
        let mut t = restore(&Scrubber::new().clean(&t), &kept);
        if t.len() > max {
            let mut end = max;
            while !t.is_char_boundary(end) {
                end -= 1;
            }
            t.truncate(end);
        }
        *s = t;
    }

    /// The other unit names the text holds (`sync@tty1.service`), in one
    /// pass: a private one gets its tagged form, and an ordinary one is put
    /// aside (into `kept`, a mark in its place) so that it is not read as an
    /// e-mail address.
    fn unit_words(&self, t: &str, kept: &mut Vec<String>) -> String {
        let in_word = |c: char| c.is_ascii_alphanumeric() || "._-@:\\".contains(c);
        let is_unit = |word: &str| {
            (word.contains('@') || word.contains("\\x40"))
                && SUFFIXES.iter().any(|s| word.ends_with(s))
        };
        let words = t
            .split(|c| !in_word(c))
            .map(|run| run.trim_end_matches(['.', ':']))
            .filter(|w| w.len() <= MAX_ID && is_unit(w));
        self.judge_all(words, true);
        let mut out = String::with_capacity(t.len());
        let mut rest = t;
        while !rest.is_empty() {
            let start = rest.find(in_word).unwrap_or(rest.len());
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            let end = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
            let (run, after) = rest.split_at(end);
            rest = after;
            let word = run.trim_end_matches(['.', ':']);
            if !is_unit(word) {
                out.push_str(run);
                continue;
            }
            if word.len() > MAX_ID {
                out.push_str("<name>");
            } else if let Some(clean) = self.judge(word, true).clean {
                out.push_str(&clean);
            } else {
                let stem = word.rsplit_once('.').map_or(word, |(stem, _)| stem);
                // behind `//` it is the user and host of an address
                if stem.contains('@') && shieldable(stem) && !out.ends_with("//") {
                    out.push_str(&mark(kept.len()));
                    kept.push(word.to_string());
                } else {
                    out.push_str(word);
                }
            }
            out.push_str(&run[word.len()..]);
        }
        out
    }
}

/// `s` with `new` for `old`. A name hidden unread may be any short word
/// (`db`), so it is replaced only where it stands as a word of its own.
fn replace_name(s: &str, old: &str, new: &str) -> String {
    if !new.starts_with("<name>~") {
        return s.replace(old, new);
    }
    if old.is_empty() {
        return s.to_string();
    }
    // a `.` goes on a word only with a letter or digit behind it
    let goes_on = |mut chars: &mut dyn Iterator<Item = char>| match chars.next() {
        Some('.') => (&mut chars).next().is_some_and(char::is_alphanumeric),
        Some(c) => c.is_alphanumeric() || c == '_' || c == '-',
        None => false,
    };
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    for (at, _) in s.match_indices(old) {
        let end = at + old.len();
        if goes_on(&mut s[..at].chars().rev()) || goes_on(&mut s[end..].chars()) {
            continue;
        }
        out.push_str(&s[from..at]);
        out.push_str(new);
        from = end;
    }
    out.push_str(&s[from..]);
    out
}

/// What stands for a name put aside.
fn mark(i: usize) -> String {
    format!("kora-name-{i}-")
}

/// Put the names back where their marks are.
fn restore(t: &str, kept: &[String]) -> String {
    let mut parts = t.split("kora-name-");
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        let name = part.split_once('-').and_then(|(i, after)| {
            let name = kept.get(i.parse::<usize>().ok()?)?;
            Some((name, after))
        });
        match name {
            Some((name, after)) => {
                out.push_str(name);
                out.push_str(after);
            }
            None => {
                out.push_str("kora-name-");
                out.push_str(part);
            }
        }
    }
    out
}

/// May a unit name (its suffix off) be held back from the text rules? Only a
/// plain template with an instance that is no domain: `admin:pw@host.example`
/// and `bob@example.com` are for the scrubber.
fn shieldable(stem: &str) -> bool {
    let Some((template, instance)) = stem.split_once('@') else {
        return true;
    };
    let plain = !template.is_empty()
        && template
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-\\".contains(&b));
    let domain = instance
        .rsplit_once('.')
        .is_some_and(|(_, last)| last.len() >= 2 && last.bytes().all(|b| b.is_ascii_alphabetic()));
    plain && !instance.contains('@') && !domain
}

#[cfg(test)]
mod tests {
    use super::replace_name;

    #[test]
    fn a_hidden_short_name_replaces_whole_words_only() {
        let hidden = "<name>~00000000";
        assert_eq!(
            replace_name(
                "db: dbus and my-db, db.example up; restart db.",
                "db",
                hidden
            ),
            format!("{hidden}: dbus and my-db, db.example up; restart {hidden}.")
        );
    }
}
