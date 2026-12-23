//! Playbooks: one TOML table per issue type (design v2 section 4).
//!
//! ```text
//! [playbook.usb_drive_dropped]
//! match     = { source = "kernel", template = "usb * USB disconnect*", device_role = "media_drive" }
//! confirm   = ["mount_missing:{mount}", "block_device_absent:{uuid}"]
//! severity  = "urgent"
//! incident  = "group by uuid for 30m"
//! explain   = "Media drive {label} left USB."
//! pause     = ["docker:sonarr", "docker:radarr", "docker:bazarr"]
//! remedy    = ["wait_for_device:{uuid}:5m", "mount:{mount}", "verify:mount_present:{mount}", "resume_paused"]
//! expect    = "the media drive is mounted again and the paused apps run"
//! cooldown  = "15m"
//! max_tries = 3
//! escalate  = ["alert:phone", "ticket:fingerprint"]
//! mode      = "warn"
//! ```
//!
//! **match** (all given parts must hold): `source`, one name or a list
//! (`["journal", "systemd"]`: any of them, FT-1383); `template`, a glob
//! ([`crate::glob`]) on the scrubbed message (also tried on the line without a
//! syslog, journal or dmesg prefix, see [`crate::logprefix`]); `unit` and `container` globs;
//! `fields`, a table of globs on event fields; `device_role`, which must be
//! one of the roles the caller gives for the device or the thing the event
//! is about; `min_severity`; and `min_count` for bursts (the deduplicated
//! event's count). Two negative parts exclude: `not_unit`, a glob the unit
//! must not match (an event with no unit passes), and `not_device_role`, a
//! role the device and the things the event is about must not have; and
//! `not_fields`, globs on fields of which none may match (FT-1565).
//!
//! `no_container = true` (FT-1383) refuses a line that came from a container;
//! a tool's own words (dnf, apt) count only when no container wrote them.
//!
//! `min_count` is the count on the event Tentacle delivers: the first line of
//! a burst is delivered alone (count 1), and the folded repeats follow as one
//! event whose count is the number of repeats after the first (FT-1385). So
//! `min_count = 2` means the line was seen at least three times. Tentacle's own
//! planner and Kora's read the same number.
//!
//! `any` (FT-1384) is a list of further match tables: the parts around it are
//! shared and the event must also match at least one entry (one level only).
//! It lets one playbook name one problem as the different lines it arrives in.
//!
//! **Sources.** A playbook names the source Tentacle really gives the line,
//! not the one a log file would suggest: a line systemd itself wrote about a
//! unit is `systemd` (only when journald's own fields prove it, FT-1369), the
//! kernel's is `kernel`, any other program's text (a service's output, syslog,
//! a container's log) is `journal`, and `app` is Tentacle's own checks of apps
//! and itself. `tests/playbook_sources.rs` in the tentacle crate keeps this
//! table honest.
//!
//! **Words** (FT-1167, FT-1168) match meaning instead of exact wording:
//! `words` is a list, every entry must be present in the message, and an
//! entry may offer alternatives split by `|` (`"die|died|exit"`). A word is
//! found regardless of case and only at the start of a word, so `die` finds
//! `died` but not `exec_die` or `studied`. `not_words` rejects the event if
//! any of its alternatives is present. Words work with or without a
//! `template` glob, and a prefix, a timestamp, extra `pid=` fields or a
//! different word order do not stop them. Quote marks are ignored for `words`.
//! A word may end in `$` (the group name must be a whole word: `sudo$` is not
//! `sudoers`), hold `*` (one to four tokens) and `**` (anything, up to 256
//! characters),
//! and a match may declare `vars = { g = ["sudo", "wheel"] }`, in which `{g}`
//! stands for each value in turn. A container's own name is blanked
//! out of the line first, as a whole token (a container called `die-x` is not
//! a die, and one called `ex` does not eat `exited`), and
//! `not_words` sees only what comes before the first quote, with every
//! `key=value` value blanked (`{q}` in a `not_words` entry stands for a
//! blanked part), so a value an attacker chooses can never hide an event.
//!
//! **Actions** are written `verb:arg:arg`. The verb must be on the fixed
//! allowlist [`ACTION_VERBS`] and a confirm check on [`CHECKS`]; this is
//! checked when the playbook loads. Arguments may hold `{field}`
//! placeholders, filled from the event at plan time and refused unless the
//! result is a [`crate::wire::safe_arg`]. A placeholder can never stand in
//! for a verb, so nothing in a log line can pick an action.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::Error;
use crate::dur::Dur;
use crate::glob;
use crate::wire::{Event, Mode, Severity, Source, Step, Urgency, safe_arg};

/// Every action verb a plan or order may hold. Each one maps to one fixed,
/// audited routine in `tentacle-act`; nothing else can run.
pub const ACTION_VERBS: &[&str] = &[
    // Storage.
    "wait_for_device",
    "mount",
    "remount_ro_check",
    // Read-only verification between steps.
    "verify",
    // Pause and resume what a playbook paused.
    "pause",
    "resume_paused",
    // systemd.
    "restart_unit",
    "start_unit",
    "stop_unit",
    "reset_failed_unit",
    // Docker.
    "restart_container",
    "start_container",
    "stop_container",
    "container_pull",
    "container_recreate",
    "container_rollback",
    // qBittorrent and the arr apps.
    "pause_torrents",
    "resume_torrents",
    "wait_imports_idle",
    // Packages.
    "apt_simulate",
    "apt_upgrade",
    "dpkg_configure",
    "reboot_if_needed",
    "reboot",
    // Network and time.
    "time_sync",
    // The Tentacle itself.
    "collector_restart",
    "spool_compact",
    // A named, ordered maintenance flow ([`crate::maintenance`]).
    "run_maintenance",
    // Escalation.
    "alert",
    "ticket",
    "record",
];

/// The escalation verbs (`escalate = [...]` may only use these).
pub const ESCALATE_VERBS: &[&str] = &["alert", "ticket", "record"];

/// Every read-only check a playbook may confirm with or `verify:` on.
pub const CHECKS: &[&str] = &[
    "mount_missing",
    "mount_present",
    "mount_readonly",
    "mount_writable",
    "block_device_absent",
    "block_device_present",
    "disk_used_above",
    "smart_worse",
    "fs_errors",
    "unit_failed",
    "unit_active",
    // `unit_restarts_above:<unit>:<n>` holds when the unit was restarted at
    // least n times (>= n) within the last 10 minutes; not the lifetime
    // NRestarts, which a unit that ran for weeks would carry forever (FT-1367).
    "unit_restarts_above",
    "timer_missed",
    "container_unhealthy",
    "container_healthy",
    "container_running",
    "container_stopped",
    "process_running",
    "memory_used_above",
    "edac_errors",
    "temperature_above",
    "psi_io_above",
    "updates_pending",
    "security_updates_pending",
    "reboot_required",
    "dpkg_interrupted",
    "packages_held",
    "apt_sources_ok",
    "simulation_clean",
    "failed_logins_above",
    "ssh_key_new",
    "sudo_user_new",
    "login_network_new",
    "link_flaps_above",
    "dns_fails",
    "gateway_reachable",
    "clock_offset_above",
    "vpn_down",
    "vpn_healthy",
    "vpn_leak_free",
    "torrents_paused",
    "torrents_active",
    "imports_idle",
    "http_ok",
    "jellyfin_stream_ok",
    "jellyfin_idle",
    "collector_stalled",
    "spool_above",
    "versions_skewed",
    "undervoltage",
    "mmc_errors",
    "heartbeat_ok",
    "clock_synced",
];

/// The pause kinds (`pause = ["docker:sonarr", "unit:foo.service", "torrents:qbittorrent"]`).
pub const PAUSE_KINDS: &[&str] = &["docker", "unit", "torrents"];

/// A step whose arguments may still hold `{field}` placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepTemplate {
    /// The verb (or, for a confirm check, the check name).
    pub verb: String,
    /// The argument templates.
    pub args: Vec<String>,
}

impl std::fmt::Display for StepTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.verb)?;
        for a in &self.args {
            write!(f, ":{a}")?;
        }
        Ok(())
    }
}

impl StepTemplate {
    /// Fill the placeholders from an event. On failure, the reasons (a
    /// missing field, or a value that is not a safe argument); the step
    /// then carries `<blocked>` in place of the bad argument.
    pub fn render(&self, event: &Event) -> (Step, Vec<String>) {
        let mut problems = Vec::new();
        let args = self
            .args
            .iter()
            .map(|a| match render_arg(a, event) {
                Ok(v) => v,
                Err(why) => {
                    problems.push(format!("{}: {why}", self.verb));
                    "<blocked>".to_string()
                }
            })
            .collect();
        (
            Step {
                verb: self.verb.clone(),
                args,
            },
            problems,
        )
    }
}

/// Fill `{field}` placeholders in one argument; the result must be a
/// [`safe_arg`].
pub fn render_arg(template: &str, event: &Event) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after
            .find('}')
            .ok_or_else(|| "unclosed placeholder".to_string())?;
        let name = &after[..close];
        let val = event
            .field(name)
            .ok_or_else(|| format!("the event has no {name}"))?;
        out.push_str(val);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    if safe_arg(&out) {
        Ok(out)
    } else {
        Err(format!(
            "{name} is not a safe argument",
            name = placeholder_names(template).join(",")
        ))
    }
}

/// Fill `{field}` placeholders in free text (an explanation). Values are
/// data: control characters are dropped and each value is cut to 200
/// characters. Missing fields show as `?`. `{count}` is the event's count.
pub fn render_text(template: &str, event: &Event) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let name = &after[..close];
        if name == "count" {
            out.push_str(&event.count.to_string());
        } else {
            let val = event.field(name).unwrap_or("?");
            out.extend(val.chars().filter(|c| !c.is_control()).take(200));
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

fn placeholder_names(s: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                names.push(&after[..close]);
                rest = &after[close + 1..];
            }
            None => break,
        }
    }
    names
}

fn valid_placeholder(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Check an argument template at load: placeholders well formed, and the
/// literal parts safe.
fn check_arg_template(a: &str) -> Result<(), String> {
    let names = placeholder_names(a);
    if a.matches('{').count() != names.len() || a.matches('}').count() != names.len() {
        return Err(format!("bad braces in {a:?}"));
    }
    if let Some(bad) = names.iter().find(|n| !valid_placeholder(n)) {
        return Err(format!("bad placeholder {{{bad}}}"));
    }
    let mut literal = a.to_string();
    for n in &names {
        literal = literal.replace(&format!("{{{n}}}"), "x");
    }
    if safe_arg(&literal) {
        Ok(())
    } else {
        Err(format!("unsafe literal argument {a:?}"))
    }
}

/// Parse `verb:arg:arg` with the verb from `allowed`.
pub fn parse_step(s: &str, allowed: &[&str], what: &str) -> Result<StepTemplate, String> {
    let mut parts = s.split(':');
    let verb = parts.next().unwrap_or("").trim();
    if verb.contains('{') {
        return Err(format!("{what} {s:?}: a placeholder cannot be the verb"));
    }
    if !allowed.contains(&verb) {
        return Err(format!("{what} {s:?}: {verb:?} is not on the allowlist"));
    }
    let args: Vec<String> = parts.map(str::to_string).collect();
    for a in &args {
        check_arg_template(a).map_err(|e| format!("{what} {s:?}: {e}"))?;
    }
    if verb == "verify" {
        let check = args
            .first()
            .ok_or_else(|| format!("{what} {s:?}: verify needs a check"))?;
        if !CHECKS.contains(&check.as_str()) {
            return Err(format!("{what} {s:?}: {check:?} is not a known check"));
        }
    }
    Ok(StepTemplate {
        verb: verb.to_string(),
        args,
    })
}

/// When this playbook applies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Match {
    /// The sources the event may come from (FT-1383); empty means any.
    pub sources: Vec<Source>,
    /// A glob on the scrubbed message.
    pub template: Option<String>,
    /// Words every one of which must be in the message (lower case; each
    /// entry is a list of alternatives, one of which must be there).
    pub words: Vec<Vec<String>>,
    /// Words none of which may be in the message (lower case).
    pub not_words: Vec<String>,
    /// A glob on the unit.
    pub unit: Option<String>,
    /// A glob on the container.
    pub container: Option<String>,
    /// The line must not come from a container (FT-1383): a container's own
    /// log can say anything, so a tool's own words are only believed outside.
    pub no_container: bool,
    /// Globs on fields (see [`Event::field`]).
    pub fields: BTreeMap<String, String>,
    /// Globs on fields that exclude: an event with any one of them does not
    /// match (a missing field excludes nothing).
    pub not_fields: BTreeMap<String, String>,
    /// A role the device (or the thing it is about) must have.
    pub device_role: Option<String>,
    /// A glob the unit must not match (no unit passes).
    pub not_unit: Option<String>,
    /// A role the device (and the things it is about) must not have.
    pub not_device_role: Option<String>,
    /// The least severity.
    pub min_severity: Option<Severity>,
    /// The least count (for bursts).
    pub min_count: Option<u64>,
    /// When not empty, the event must also match at least one of these
    /// (FT-1384): the parts above are shared, each entry adds its own.
    pub any: Vec<Match>,
}

impl Match {
    /// Does the event match? `roles` are the roles the caller knows for
    /// the device and the things the event is about.
    pub fn matches(&self, e: &Event, roles: &BTreeSet<String>) -> bool {
        if !self.sources.is_empty() && !self.sources.contains(&e.source) {
            return false;
        }
        if let Some(sev) = self.min_severity
            && e.severity < sev
        {
            return false;
        }
        if let Some(c) = self.min_count
            && e.count < c
        {
            return false;
        }
        if let Some(role) = &self.device_role
            && !roles.contains(role)
        {
            return false;
        }
        if let Some(role) = &self.not_device_role
            && roles.contains(role)
        {
            return false;
        }
        if let Some(p) = &self.not_unit
            && e.unit.as_deref().is_some_and(|u| glob::matches(p, u))
        {
            return false;
        }
        if self.no_container && e.container.is_some() {
            return false;
        }
        let glob_on = |pat: &Option<String>, val: Option<&str>| match pat {
            None => true,
            Some(p) => val.is_some_and(|v| glob::matches(p, v)),
        };
        // A template is anchored at the start of the line, so it is also tried
        // on the line without a syslog, journal or dmesg envelope in front.
        let template_ok = match &self.template {
            None => true,
            Some(p) => {
                glob::matches(p, &e.message)
                    || crate::logprefix::strip(&e.message).is_some_and(|s| glob::matches(p, s))
            }
        };
        // A playbook about units (a `unit` glob, or a systemd source) means
        // system units: an event the Tentacle marked as from a user's own
        // systemd manager (`unit_scope` = `user:<uid>`) never matches it,
        // whatever the unit is called (FT-1369).
        if (self.unit.is_some()
            || (e.source == Source::Systemd && self.sources.contains(&Source::Systemd)))
            && e.field("unit_scope").is_some_and(|s| s != "system")
        {
            return false;
        }
        if !template_ok
            || !glob_on(&self.unit, e.unit.as_deref())
            || !glob_on(&self.container, e.container.as_deref())
        {
            return false;
        }
        if (!self.words.is_empty() || !self.not_words.is_empty()) && !self.words_hold(e) {
            return false;
        }
        if !self
            .fields
            .iter()
            .all(|(k, p)| e.field(k).is_some_and(|v| glob::matches(p, v)))
        {
            return false;
        }
        if self
            .not_fields
            .iter()
            .any(|(k, p)| e.field(k).is_some_and(|v| glob::matches(p, v)))
        {
            return false;
        }
        self.any.is_empty() || self.any.iter().any(|m| m.matches(e, roles))
    }

    /// Do `words` and `not_words` hold for the event's message? The event's
    /// container name is blanked first (a container may be called `die-x`
    /// or `unhealthy-app`), so only the line's own wording counts.
    fn words_hold(&self, e: &Event) -> bool {
        let mut text: String = e
            .message
            .chars()
            .take(glob::MAX_TEXT)
            .map(|c| if c == MASK { ' ' } else { c })
            .collect::<String>()
            .to_lowercase();
        if let Some(name) = e.container.as_deref().map(str::to_lowercase) {
            blank_name(&mut text, &name);
        }
        // Quote marks are not wording: `add 'bob' to group 'sudo'` and
        // `add bob to group sudo` are the same line for `words`.
        let plain: String = text
            .chars()
            .filter(|c| !matches!(c, '\'' | '"' | '`'))
            .collect();
        if !self
            .words
            .iter()
            .all(|alts| alts.iter().any(|w| has_word(&plain, w)))
        {
            return false;
        }
        if self.not_words.is_empty() {
            return true;
        }
        // Whatever follows a quote, and every `key=value` value, can be
        // chosen by an attacker, so `not_words` never sees it.
        let masked = mask_values(&text);
        !self.not_words.iter().any(|w| has_word(&masked, w))
    }
}

/// Blank the last whole-token occurrence of a container `name` in `text`
/// (the event's own `container <action> <name>` puts the name after the
/// action). A token is delimited by anything but a letter, digit, `_`, `-`
/// or `.`, so a container called `ex`, `it`, `health` or `die` never eats
/// part of `exited`, `unhealthy` or `died`.
fn blank_name(text: &mut String, name: &str) {
    if name.is_empty() {
        return;
    }
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let last = text
        .rmatch_indices(name)
        .find(|(i, _)| {
            !text[..*i].chars().next_back().is_some_and(name_char)
                && !text[i + name.len()..].chars().next().is_some_and(name_char)
        })
        .map(|(i, _)| i);
    if let Some(i) = last {
        text.replace_range(i..i + name.len(), &MASK.to_string());
    }
}

/// The stand-in for a masked value. A private-use character, scrubbed from
/// the text first so a log line cannot contain one itself; write it `{q}` in
/// a `not_words` entry.
pub const MASK: char = '\u{E000}';

/// What `not_words` may see of a line: everything before the first quote
/// (`'`, `"` or a backtick; the rest, balanced or not, is replaced by one
/// [`MASK`]) with every `key=value` value replaced by [`MASK`]. A value an
/// attacker chooses, with quotes, spaces or phrases in it, therefore can
/// never forge or satisfy an exclusion.
fn mask_values(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' || c == '`' {
            out.push(MASK);
            break;
        } else if c == '=' {
            out.push('=');
            i += 1;
            while chars.get(i).is_some_and(|&n| {
                !n.is_whitespace() && n != ',' && n != ')' && n != '\'' && n != '"' && n != '`'
            }) {
                i += 1;
            }
            out.push(MASK);
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Is `word` (lower case) in `text` (lower case) starting at the start of a
/// word? A word starts after anything that is not a letter, a digit or `_`.
fn has_word(text: &str, word: &str) -> bool {
    let (word, end_b) = split_end(word);
    if word.contains('*') {
        return has_pattern(text, word, end_b);
    }
    let needs_boundary = word.chars().next().is_some_and(|c| c.is_alphanumeric());
    text.match_indices(word).any(|(i, _)| {
        (!needs_boundary
            || text[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_')))
            && (!end_b || ends_word(text, i + word.len()))
    })
}

/// A word ending in `$` must also end a word: the next character is not a
/// letter, a digit, `_` or `-` (so `sudo$` is `sudo` but not `sudoers`).
fn split_end(word: &str) -> (&str, bool) {
    match word.strip_suffix('$') {
        Some(w) if !w.is_empty() => (w, true),
        _ => (word, false),
    }
}

fn ends_word(text: &str, pos: usize) -> bool {
    text[pos..]
        .chars()
        .next()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-'))
}

/// One piece of a word with wildcards.
#[derive(Debug, PartialEq, Eq)]
enum Seg {
    /// Literal text.
    Lit(String),
    /// `*`: one to four tokens, each a run of characters that are not white
    /// space, one space apart.
    Tok,
    /// `**`: anything, up to [`ANY_WINDOW`] characters before the next literal.
    Any,
}

/// How far `**` may reach.
const ANY_WINDOW: usize = 256;

/// Split a word with `*` and `**` into segments, and check its shape: it
/// starts and ends with a literal, wildcards are never adjacent, and a `*`
/// is followed by a literal that starts with white space (so a token is
/// always one whole token).
fn compile_word(word: &str) -> Result<Vec<Seg>, String> {
    let chars: Vec<char> = word.chars().collect();
    let mut segs = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '*' {
            if !lit.is_empty() {
                segs.push(Seg::Lit(std::mem::take(&mut lit)));
            }
            if chars.get(i + 1) == Some(&'*') {
                segs.push(Seg::Any);
                i += 2;
            } else {
                segs.push(Seg::Tok);
                i += 1;
            }
        } else {
            lit.push(chars[i]);
            i += 1;
        }
    }
    if !lit.is_empty() {
        segs.push(Seg::Lit(lit));
    }
    let bad = |m: &str| Err(format!("word {word:?}: {m}"));
    if !matches!(segs.first(), Some(Seg::Lit(_))) || !matches!(segs.last(), Some(Seg::Lit(_))) {
        return bad("a wildcard word starts and ends with text");
    }
    for w in segs.windows(2) {
        match (&w[0], &w[1]) {
            (Seg::Lit(_), Seg::Lit(_)) => return bad("two pieces of text in a row"),
            (Seg::Tok | Seg::Any, Seg::Tok | Seg::Any) => return bad("two wildcards in a row"),
            (Seg::Tok, Seg::Lit(l)) if !l.starts_with(char::is_whitespace) => {
                return bad("text after * must start with a space");
            }
            _ => {}
        }
    }
    Ok(segs)
}

/// Does a word with wildcards occur in `text`, starting at the start of a word?
fn has_pattern(text: &str, word: &str, end_b: bool) -> bool {
    let Ok(segs) = compile_word(word) else {
        return false;
    };
    let Some(Seg::Lit(first)) = segs.first() else {
        return false;
    };
    let needs_boundary = first.chars().next().is_some_and(|c| c.is_alphanumeric());
    text.match_indices(first.as_str()).any(|(i, _)| {
        (!needs_boundary
            || text[..i]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_')))
            && seg_match(text, i + first.len(), &segs[1..], end_b)
    })
}

fn seg_match(text: &str, pos: usize, segs: &[Seg], end_b: bool) -> bool {
    match segs.first() {
        None => !end_b || ends_word(text, pos),
        Some(Seg::Lit(l)) => {
            text[pos..].starts_with(l.as_str()) && seg_match(text, pos + l.len(), &segs[1..], end_b)
        }
        Some(Seg::Tok) => {
            // One to four tokens, one space apart; try each length.
            let mut end = pos;
            for n in 0..MAX_TOK_RUN {
                if n > 0 {
                    // One space, then the next token must start.
                    if !text[end..].starts_with(' ')
                        || text[end + 1..]
                            .chars()
                            .next()
                            .is_none_or(char::is_whitespace)
                    {
                        return false;
                    }
                    end += 1;
                }
                let run = text[end..]
                    .find(char::is_whitespace)
                    .unwrap_or(text.len() - end);
                if run == 0 {
                    return false;
                }
                end += run;
                if seg_match(text, end, &segs[1..], end_b) {
                    return true;
                }
            }
            false
        }
        Some(Seg::Any) => {
            let Some(Seg::Lit(l)) = segs.get(1) else {
                return false;
            };
            let mut end = (pos + ANY_WINDOW).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text[pos..]
                .match_indices(l.as_str())
                .take_while(|(j, _)| pos + j <= end)
                .any(|(j, _)| seg_match(text, pos + j + l.len(), &segs[2..], end_b))
        }
    }
}

/// Most tokens one `*` stands for.
const MAX_TOK_RUN: usize = 4;

/// Most `words` entries, alternatives per entry and characters per word.
pub const MAX_WORD_GROUPS: usize = 16;
/// Most alternatives in one entry of `words` or `not_words`.
pub const MAX_WORD_ALTS: usize = 32;
/// Most alternatives in one entry once `vars` are expanded.
pub const MAX_WORD_EXPANDED: usize = 64;
/// Most values in one `vars` list.
pub const MAX_VAR_VALUES: usize = 16;
/// Longest single word.
pub const MAX_WORD_LEN: usize = 64;

/// Split one `a|b|c` entry into trimmed, lower-case alternatives.
fn parse_alts(
    entry: &str,
    what: &str,
    vars: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<String>, String> {
    let raw: Vec<String> = entry
        .split('|')
        .map(|a| a.trim().to_lowercase().replace("{q}", &MASK.to_string()))
        .collect();
    if raw.len() > MAX_WORD_ALTS {
        return Err(format!(
            "{what} {entry:?}: more than {MAX_WORD_ALTS} alternatives"
        ));
    }
    // `{name}` becomes each value of the match's `vars.name` in turn.
    let mut alts = raw;
    for (name, values) in vars {
        let key = format!("{{{}}}", name.to_lowercase());
        alts = alts
            .into_iter()
            .flat_map(|a| {
                if a.contains(&key) {
                    values
                        .iter()
                        .map(|v| a.replace(&key, &v.to_lowercase()))
                        .collect()
                } else {
                    vec![a]
                }
            })
            .collect();
    }
    if alts.len() > MAX_WORD_EXPANDED {
        return Err(format!(
            "{what} {entry:?}: more than {MAX_WORD_EXPANDED} alternatives once vars are expanded"
        ));
    }
    for a in &alts {
        if a.contains('*') {
            compile_word(split_end(a).0).map_err(|e| format!("{what} {entry:?}: {e}"))?;
        }
        if a.is_empty() {
            return Err(format!("{what} {entry:?}: an empty word"));
        }
        if a.chars().count() > MAX_WORD_LEN {
            return Err(format!(
                "{what} {entry:?}: a word over {MAX_WORD_LEN} characters"
            ));
        }
    }
    Ok(alts)
}

/// `incident = "group by uuid for 30m"`: follow-on events with the same
/// value of `field` join the same key for `window`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncidentRule {
    /// The field that names the incident.
    pub field: String,
    /// How long it stays open.
    pub window: Dur,
}

impl IncidentRule {
    /// Parse `group by <field> for <duration>`.
    pub fn parse(s: &str) -> Result<IncidentRule, String> {
        let w: Vec<&str> = s.split_whitespace().collect();
        match w.as_slice() {
            ["group", "by", field, "for", dur] if valid_placeholder(field) => Ok(IncidentRule {
                field: (*field).to_string(),
                window: Dur::parse(dur)?,
            }),
            _ => Err(format!(
                "incident {s:?}: write \"group by <field> for <duration>\""
            )),
        }
    }
}

/// A loaded, checked playbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playbook {
    /// Its id (the TOML table name).
    pub id: String,
    /// When it applies.
    pub matcher: Match,
    /// Read-only checks that confirm the problem.
    pub confirm: Vec<StepTemplate>,
    /// How urgent.
    pub urgency: Urgency,
    /// How follow-on events group.
    pub incident: Option<IncidentRule>,
    /// The explanation template.
    pub explain: String,
    /// What to pause first (each becomes a `pause:<kind>:<name>` step).
    pub pause: Vec<StepTemplate>,
    /// The fix, in order.
    pub remedy: Vec<StepTemplate>,
    /// What should be true afterwards.
    pub expect: String,
    /// The least time between two plans for the same key.
    pub cooldown: Dur,
    /// Plans per key before escalating.
    pub max_tries: u32,
    /// What to do when the tries run out.
    pub escalate: Vec<StepTemplate>,
    /// The mode.
    pub mode: Mode,
    /// Playbooks that make no plan for a unit while this one has a plan for
    /// it (FT-1384): a unit in a restart loop is not restarted again by
    /// `unit_failed`.
    pub supersedes: Vec<String>,
    /// When the event itself proves the problem (a line that can only be a
    /// restart loop), the cover starts at the first plan; without a proof it
    /// starts only once the plan escalates or its check passes.
    pub supersede_on: Option<Match>,
    /// Record only, though the problem has a fix (FT-1371): the helper cannot
    /// run it, so the remedy is a `record`. Kora still counts the returns of
    /// the problem and asks for a person after `max_tries`.
    pub count_returns: bool,
}

impl Playbook {
    /// Every verb this playbook can ever put in a plan (pause, remedy and
    /// escalation; `run_maintenance` adds its flow's verbs at plan time).
    pub fn verbs(&self) -> BTreeSet<&str> {
        let mut v: BTreeSet<&str> = BTreeSet::new();
        for s in self.pause.iter().chain(&self.remedy).chain(&self.escalate) {
            v.insert(s.verb.as_str());
        }
        v
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMatch {
    source: Option<OneOrMany>,
    template: Option<String>,
    #[serde(default)]
    words: Vec<String>,
    #[serde(default)]
    not_words: Vec<String>,
    #[serde(default)]
    vars: BTreeMap<String, Vec<String>>,
    unit: Option<String>,
    container: Option<String>,
    #[serde(default)]
    no_container: bool,
    #[serde(default)]
    fields: BTreeMap<String, String>,
    #[serde(default)]
    not_fields: BTreeMap<String, String>,
    device_role: Option<String>,
    not_unit: Option<String>,
    not_device_role: Option<String>,
    min_severity: Option<Severity>,
    min_count: Option<u64>,
    #[serde(default)]
    any: Vec<RawMatch>,
}

/// `source = "journal"` or `source = ["journal", "systemd"]`.
#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPlaybook {
    #[serde(rename = "match")]
    matcher: RawMatch,
    #[serde(default)]
    confirm: Vec<String>,
    severity: Urgency,
    incident: Option<String>,
    explain: String,
    #[serde(default)]
    pause: Vec<String>,
    #[serde(default)]
    remedy: Vec<String>,
    expect: Option<String>,
    cooldown: Option<Dur>,
    max_tries: Option<u32>,
    #[serde(default)]
    escalate: Vec<String>,
    mode: Option<Mode>,
    #[serde(default)]
    supersedes: Vec<String>,
    supersede_on: Option<RawMatch>,
    #[serde(default)]
    count_returns: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    #[serde(default)]
    playbook: BTreeMap<String, RawPlaybook>,
}

/// Longest playbook id.
pub const MAX_PLAYBOOK_ID: usize = 64;

/// Parse every `[playbook.<id>]` table in a TOML text.
pub fn parse(text: &str) -> Result<Vec<Playbook>, Error> {
    let raw: RawFile =
        toml::from_str(text).map_err(|e| Error::new("playbook file", e.message().to_string()))?;
    raw.playbook
        .into_iter()
        .map(|(id, r)| build(id, r))
        .collect()
}

/// Build one match table. `nested` is true inside `any`, which may not
/// nest again.
fn build_match(raw: RawMatch, nested: bool) -> Result<Match, String> {
    let sources = match &raw.source {
        None => Vec::new(),
        Some(OneOrMany::One(s)) => vec![parse_source(s)?],
        Some(OneOrMany::Many(list)) => {
            if list.is_empty() || list.len() > Source::ALL.len() {
                return Err("source: a name or a list of one to ten names".into());
            }
            let mut v = Vec::new();
            for s in list {
                let src = parse_source(s)?;
                if !v.contains(&src) {
                    v.push(src);
                }
            }
            v
        }
    };
    if raw.words.len() > MAX_WORD_GROUPS || raw.not_words.len() > MAX_WORD_GROUPS {
        return Err(format!(
            "words and not_words take at most {MAX_WORD_GROUPS} entries each"
        ));
    }
    for (name, values) in &raw.vars {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || values.is_empty()
            || values.len() > MAX_VAR_VALUES
            || values
                .iter()
                .any(|v| v.trim().is_empty() || v.contains(['|', '{', '}']))
        {
            return Err(format!(
                "vars.{name}: a name of a-z 0-9 _ and 1 to {MAX_VAR_VALUES} plain values"
            ));
        }
    }
    let vars = &raw.vars;
    let words = raw
        .words
        .iter()
        .map(|w| parse_alts(w, "words", vars))
        .collect::<Result<Vec<_>, _>>()?;
    let mut not_words = Vec::new();
    for w in &raw.not_words {
        not_words.extend(parse_alts(w, "not_words", vars)?);
    }
    if nested && !raw.any.is_empty() {
        return Err("any: entries cannot hold another any".into());
    }
    if raw.any.len() > MAX_ANY {
        return Err(format!("any takes at most {MAX_ANY} entries"));
    }
    let any = raw
        .any
        .into_iter()
        .map(|m| build_match(m, true))
        .collect::<Result<Vec<_>, _>>()?;
    if any.iter().any(|m| *m == Match::default()) {
        return Err("any: an entry must say something".into());
    }
    Ok(Match {
        sources,
        template: raw.template,
        words,
        not_words,
        unit: raw.unit,
        container: raw.container,
        no_container: raw.no_container,
        fields: raw.fields,
        not_fields: raw.not_fields,
        device_role: raw.device_role,
        not_unit: raw.not_unit,
        not_device_role: raw.not_device_role,
        min_severity: raw.min_severity,
        min_count: raw.min_count,
        any,
    })
}

fn parse_source(s: &str) -> Result<Source, String> {
    Source::parse(s).ok_or_else(|| format!("unknown source {s:?}"))
}

/// The most entries an `any` may hold.
pub const MAX_ANY: usize = 8;

fn build(id: String, r: RawPlaybook) -> Result<Playbook, Error> {
    let ctx = format!("playbook {}", crate::wire::trunc(&id, MAX_PLAYBOOK_ID));
    let err = |m: String| Error::new(ctx.clone(), m);
    if id.is_empty()
        || id.len() > MAX_PLAYBOOK_ID
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(err("the id must be lower case letters, digits and _".into()));
    }
    let self_id = id.clone();
    let matcher = build_match(r.matcher, false).map_err(&err)?;
    if matcher == Match::default() {
        return Err(err("match must say something".into()));
    }
    let confirm = r
        .confirm
        .iter()
        .map(|s| parse_step(s, CHECKS, "confirm"))
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let pause = r
        .pause
        .iter()
        .map(|s| {
            let (kind, name) = s
                .split_once(':')
                .ok_or_else(|| format!("pause {s:?}: write kind:name"))?;
            if !PAUSE_KINDS.contains(&kind) {
                return Err(format!("pause {s:?}: kind must be one of {PAUSE_KINDS:?}"));
            }
            check_arg_template(name).map_err(|e| format!("pause {s:?}: {e}"))?;
            Ok(StepTemplate {
                verb: "pause".to_string(),
                args: vec![kind.to_string(), name.to_string()],
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let remedy = r
        .remedy
        .iter()
        .map(|s| parse_step(s, ACTION_VERBS, "remedy"))
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    if remedy
        .iter()
        .any(|s| ESCALATE_VERBS.contains(&s.verb.as_str()) && s.verb != "record")
    {
        return Err(err("alert and ticket belong in escalate, not remedy".into()));
    }
    let escalate = r
        .escalate
        .iter()
        .map(|s| parse_step(s, ESCALATE_VERBS, "escalate"))
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let incident = r
        .incident
        .as_deref()
        .map(IncidentRule::parse)
        .transpose()
        .map_err(err)?;
    let max_tries = r.max_tries.unwrap_or(3);
    if max_tries == 0 || max_tries > 100 {
        return Err(err("max_tries must be 1 to 100".into()));
    }
    if r.supersedes.len() > MAX_ANY
        || r.supersedes.iter().any(|id| {
            id.is_empty()
                || id.len() > MAX_PLAYBOOK_ID
                || *id == self_id
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
    {
        return Err(err(
            "supersedes: up to 8 other playbook ids (a-z 0-9 _)".into()
        ));
    }
    if r.explain.trim().is_empty() {
        return Err(err("explain must not be empty".into()));
    }
    let supersede_on = r
        .supersede_on
        .map(|m| build_match(m, false))
        .transpose()
        .map_err(&err)?;
    if supersede_on.is_some() && r.supersedes.is_empty() {
        return Err(err("supersede_on needs supersedes".into()));
    }
    Ok(Playbook {
        id,
        matcher,
        confirm,
        urgency: r.severity,
        incident,
        explain: r.explain,
        pause,
        remedy,
        expect: r.expect.unwrap_or_default(),
        cooldown: r.cooldown.unwrap_or(Dur(15 * 60)),
        max_tries,
        escalate,
        mode: r.mode.unwrap_or(Mode::Warn),
        supersedes: r.supersedes,
        supersede_on,
        count_returns: r.count_returns,
    })
}
