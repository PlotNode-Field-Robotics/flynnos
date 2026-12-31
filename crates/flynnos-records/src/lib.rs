//! FlynnOS record types (Stage 3 WP-A; F-061.3).
//!
//! The fifteen record types are a closed list ([`types::RECORD_TYPES`]);
//! a kind inside a type is data. This crate registers the new kinds:
//!
//! - `decision` (`F-n`) and the append-only `legacy_decision` (`D-n`): the
//!   decision registers, with the owner's words kept apart from the reading;
//!   both keep their old numbers and display padded (`F-058`);
//! - `rule` (`RL-n`) and `instruction` (`IN-n`): Class 2, proposed until the
//!   owner confirms;
//! - `procedure` (`PRC-n`), an instruction-record subtype: a skill's files as
//!   blobs, the manifest digest as its content hash, live only on the
//!   owner's confirm ([`procedure`]);
//! - `checkpoint` and `handoff` (`CP-n`, one counter), `status_update`
//!   (`SU-n`, a dated note of what was done, FT-677) and `open_loop`
//!   (`OL-n`);
//! - `mark` (`MK-n`, its own type, FT-715): Flynn's highlights, notes and
//!   favourites on GEM pages, stored apart from the page ([`mark`]);
//! - `note` (`NT-n`, its own type, FT-860, F-085): Flynn's loose thinking or
//!   an agent's note for him, linked to any item; `author` is worked out
//!   from the creating write ([`note_author`]), and an agent never changes
//!   the title or body of Flynn's note (RC-050, RL-18);
//! - the minimal `person` (`PE-n`), `service` (`SV-n`) and `device` (`DV-n`).
//!
//! Payloads are flat (at most two levels) and every list is closed; the item
//! store checks both. The CLU rules ([`rules`]) and ops ([`ops`]) make Class 2
//! records safe: only the owner confirms, and nothing is served as a rule
//! unless the owner's write and a matching content hash say so
//! ([`source::RecordRules`]). The plugin never writes.
#![forbid(unsafe_code)]

mod handoff;
pub mod kinds;
pub mod mark;
pub mod mentions;
pub mod ops;
pub mod procedure;
pub mod rules;
pub mod source;
pub mod tick;
pub mod types;

use flynnos_items::ids::{MAX_NUM, make_id};
use flynnos_items::model::{Event, ItemState, Meta, View};
use flynnos_items::schema::{FieldMap, HomeZone, KindSpec, LinkType, Problem, Schema, Warning};
use kinds::{
    CHECKPOINT, DECISION, DECISION_STATUSES, DEVICE, DEVICE_STATES, GOES_LIVE, HANDOFF,
    HANDOFF_STATES, INSTRUCTION, LEGACY_DECISION, LOOP_STATES, MARK, NOTE, OPEN_LOOP, PERSON,
    PROCEDURE, PROCEDURE_STATES, RULE, RULE_STATES, SERVICE, STATUS_UPDATE, STATUS_UPDATE_PREFIX,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

pub mod promises;
pub use source::RecordRules;
pub use types::{RECORD_TYPES, check_registry, class_of, type_of};

/// The records model as the item store sees it.
pub struct RecordSchema {
    kinds: Vec<KindSpec>,
    /// The link types this schema adds to the standard table.
    links: Vec<LinkType>,
    /// The home zone an open loop's due day is judged in (UTC without one).
    zone: Option<HomeZone>,
}

impl Default for RecordSchema {
    fn default() -> Self {
        RecordSchema {
            kinds: kinds::kind_specs(),
            links: vec![LinkType {
                name: "follows".into(),
                acyclic: false,
                description: "the status update this one comes after".into(),
            }],
            zone: None,
        }
    }
}

/// The records plugin, ready for `PluginsBuilder::add`: the schema, the ops
/// ([`ops`]) and the `RC-n` rules ([`rules`]).
pub fn plugin() -> flynnos_tron::Plugin {
    plugin_with(RecordSchema::default())
}

/// [`plugin`], with due days judged in the home zone `zone`.
pub fn plugin_in(zone: HomeZone) -> flynnos_tron::Plugin {
    plugin_with(RecordSchema {
        zone: Some(zone),
        ..RecordSchema::default()
    })
}

fn plugin_with(schema: RecordSchema) -> flynnos_tron::Plugin {
    flynnos_tron::Plugin {
        schema: Arc::new(schema),
        ops: ops::specs(),
        rules: rules::pack(),
    }
}

/// The start-up checks over a ledger's view: no ticket of the removed kind
/// `decision` may be there (R7: the kind moved to its own series), and no
/// item may have a kind that is in none of the fifteen types.
pub fn check_view(view: &View, schema: &dyn Schema) -> Result<(), String> {
    for it in view.items.values().filter(|i| !i.voided) {
        let (prefix, _) = flynnos_items::ids::split_id(it.id).unwrap_or_default();
        if it.kind == DECISION && prefix == "FT" {
            return Err(format!(
                "{} is a ticket of the removed kind decision; decisions are F-n records now",
                flynnos_items::ids::display(it.id)
            ));
        }
        if schema.kind(&it.kind).is_some() && type_of(&it.kind).is_none() {
            return Err(format!(
                "{} has kind {}, which is in none of the record types",
                flynnos_items::ids::display(it.id),
                it.kind
            ));
        }
    }
    Ok(())
}

/// The live (not voided) status updates with a number below `before` (all of
/// them when `None`), newest first: ids are handed out in the order of writing.
pub fn status_updates(v: &View, before: Option<u64>) -> impl Iterator<Item = &ItemState> {
    let id = |n: u64| make_id(STATUS_UPDATE_PREFIX, n);
    let last = before.map_or(MAX_NUM, |b| b.saturating_sub(1).min(MAX_NUM));
    id(1)
        .zip(id(last))
        .into_iter()
        .flat_map(|(lo, hi)| v.items.range(lo..=hi).rev())
        .map(|(_, it)| it)
        .filter(|it| it.kind == STATUS_UPDATE && !it.voided)
}

/// The live (not voided) marks, newest first: ids are handed out in the order
/// of writing. `target` keeps only the marks on that target.
pub fn marks<'a>(v: &'a View, target: Option<&'a str>) -> impl Iterator<Item = &'a ItemState> {
    let id = |n: u64| make_id(kinds::MARK_PREFIX, n);
    id(1)
        .zip(id(MAX_NUM))
        .into_iter()
        .flat_map(|(lo, hi)| v.items.range(lo..=hi).rev())
        .map(|(_, it)| it)
        .filter(move |it| {
            it.kind == MARK
                && !it.voided
                && target.is_none_or(|t| it.fields.get("target").and_then(Value::as_str) == Some(t))
        })
}

/// The author a note shows: `flynn` when Flynn wrote it (the owner, or
/// Flynn signed in on the Portal, as the creating write's engine record
/// says), else the name of the agent that wrote it (`agent:flynn` for an
/// agent whose name is Flynn's). Worked out from the
/// ledger, never from a field, so no caller can set or spoof it.
pub fn note_author(v: &View, it: &ItemState) -> String {
    if note_by_flynn(v, it) {
        "flynn".to_owned()
    } else if it.created.agent.eq_ignore_ascii_case("flynn") {
        // an agent whose door is named like Flynn is still not Flynn
        format!("agent:{}", it.created.agent)
    } else {
        it.created.agent.clone()
    }
}

/// Whether Flynn wrote the note: the write that created it came from the
/// owner or from Flynn on the Portal ([`flynnos_tron::clu::written_by_owner`]).
pub fn note_by_flynn(v: &View, it: &ItemState) -> bool {
    v.journal
        .get(&it.created.rc)
        .is_some_and(|j| flynnos_tron::clu::written_by_owner(&j.blob.parse()))
}

/// The live notes about item `id` (an `about` link from the note to it), in
/// id order (FT-861): what every read of an item shows as its notes.
pub fn notes_about(v: &View, id: u64) -> Vec<&ItemState> {
    let mut out: Vec<&ItemState> = v
        .backlinks(id)
        .into_iter()
        .filter(|l| l.live() && l.ty == "about")
        .filter_map(|l| flynnos_items::model::id_of_ref(&l.from))
        .filter_map(|n| v.items.get(&n))
        .filter(|n| n.kind == NOTE && !n.voided)
        .collect();
    out.sort_by_key(|n| n.id);
    out.dedup_by_key(|n| n.id);
    out
}

/// A note's one-line name: its title, or else the first line of its body
/// with text in it, at most `max` characters (an ellipsis marks a cut).
pub fn note_title(it: &ItemState, max: usize) -> String {
    let title = it
        .fields
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let line = title.unwrap_or_else(|| {
        it.fields
            .get("body")
            .and_then(Value::as_str)
            .and_then(|b| b.lines().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or("")
    });
    if line.chars().count() > max {
        let mut s: String = line.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    } else {
        line.to_owned()
    }
}

/// Who last changed a status update's text after it was written, and when;
/// `None` when nobody did (a link to it or a comment is not a correction).
pub fn corrected(it: &ItemState) -> Option<&Meta> {
    it.history
        .iter()
        .rev()
        .find(|h| matches!(h.ev, Event::Patched { .. }))
        .map(|h| &h.meta)
}

fn bad(path: String, msg: impl Into<String>) -> Problem {
    Problem::new(path, "invalid_argument", msg)
}

/// A procedure's own checks, on whatever of its fields the map holds (a
/// create, or an update's merged fields): the name, the manifest, the
/// selectors, and that `digest` is the digest of `name` and `files`.
fn validate_procedure(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let name = fields.get("name").and_then(Value::as_str);
    if let Some(n) = name
        && let Err(m) = procedure::name_ok(n)
    {
        out.push(bad(format!("{path}/name"), m));
    }
    let files = fields.get("files").map(procedure::files_of);
    if let Some(Err(m)) = &files {
        out.push(bad(format!("{path}/files"), m.clone()));
    }
    for (i, s) in fields
        .get("focus_on")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !s.as_str().is_some_and(procedure::selector_ok) {
            out.push(
                bad(
                    format!("{path}/focus_on/{i}"),
                    "a focus is an item kind or tag:<tag>",
                )
                .fix("build, project, tag:power"),
            );
        }
    }
    let digest = fields.get("digest").and_then(Value::as_str);
    if let Some(d) = digest
        && !procedure::digest_ok(d)
    {
        out.push(bad(
            format!("{path}/digest"),
            "digest is sha256: and 64 hex",
        ));
    }
    if let (Some(_), Some(Ok(_)), Some(d), Some(_)) = (name, &files, digest, fields.get("version"))
        && out.is_empty()
        && let Some(want) = procedure::digest_of(fields)
        && d != want
    {
        out.push(
            Problem::new(
                format!("{path}/digest"),
                "illegal_state",
                format!("digest mismatch: the name, version, focus_on and files give {want}"),
            )
            .fix("send the digest of the manifest, or use the propose op, which works it out"),
        );
    }
    out
}

/// Whether a status update names the whole range it covers, so its body may
/// be left out.
fn has_range(fields: &FieldMap) -> bool {
    fields.contains_key("from_m") && fields.contains_key("to_m")
}

/// A status update's own checks, on whatever of its fields the map holds: a
/// title of one line, neither it nor the body blank, and a range that does
/// not run backwards.
fn validate_status_update(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    for key in ["title", "body"] {
        let Some(s) = fields.get(key).and_then(Value::as_str) else {
            continue;
        };
        if s.trim().is_empty() {
            out.push(bad(
                format!("{path}/{key}"),
                format!("{key} must not be blank"),
            ));
        } else if key == "title" && s.contains(['\n', '\r']) {
            out.push(bad(format!("{path}/{key}"), "title is one line").fix("put the rest in body"));
        }
    }
    let m = |k: &str| fields.get(k).and_then(Value::as_i64);
    if let (Some(from), Some(to)) = (m("from_m"), m("to_m"))
        && to < from
    {
        out.push(bad(
            format!("{path}/to_m"),
            "to_m must not be before from_m",
        ));
    }
    out
}

/// A path of a work order, relative to the repository: an exact path, or a
/// folder and everything under it (`dir/**`). No other pattern, nothing
/// absolute and no `..`.
pub fn order_path_ok(p: &str) -> bool {
    let p = p.strip_suffix("/**").unwrap_or(p);
    !p.trim().is_empty()
        && !p.starts_with(['/', '~'])
        && p.as_bytes().get(1) != Some(&b':')
        && p.split('/').all(|part| part != "..")
        && !p.contains(['*', '?', '[', ']', '{', '}', '\\', '\n', '\r'])
}

/// A handoff's own checks, on whatever of its fields the map holds: its paths,
/// and each returned line once, within `remaining` when the map has it, with a
/// reason if it was not met.
fn validate_handoff(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let list = |k: &str| {
        fields
            .get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    for (i, p) in list("paths").enumerate() {
        if p.as_str().is_some_and(|p| !order_path_ok(p)) {
            out.push(
                bad(
                    format!("{path}/paths/{i}"),
                    "a path is relative to the repository: an exact path or dir/**, with no .. and no other pattern",
                )
                .fix("src/lib.rs, or src/recall/**"),
            );
        }
    }
    let lines = fields.get("remaining").and_then(Value::as_array);
    let mut answered = BTreeSet::new();
    for (i, line) in list("returned").enumerate() {
        if let Some(n) = line.get("n").and_then(Value::as_u64) {
            if !answered.insert(n) {
                out.push(bad(
                    format!("{path}/returned/{i}/n"),
                    format!("line {n} is answered twice"),
                ));
            } else if let Some(l) = lines
                && (n == 0 || n > l.len() as u64)
            {
                out.push(bad(
                    format!("{path}/returned/{i}/n"),
                    format!(
                        "there is no line {n}: remaining has {} lines, counted from 1",
                        l.len()
                    ),
                ));
            }
        }
        let why = line.get("why").and_then(Value::as_str);
        if line.get("met") == Some(&Value::Bool(false)) && why.is_none_or(|w| w.trim().is_empty()) {
            out.push(bad(
                format!("{path}/returned/{i}/why"),
                "why is required when met is false",
            ));
        }
    }
    out
}

/// What a `rule`'s `applies_to` entry may name.
const TRIGGERS: [&str; 4] = ["op", "kind", "field", "tag"];

/// One `applies_to` entry: `op:<op>`, `kind:<kind>`, `field:<name>` or
/// `tag:<tag>`, or several joined by `+`.
fn trigger_ok(entry: &str) -> bool {
    entry.split('+').all(|part| {
        part.split_once(':').is_some_and(|(what, name)| {
            TRIGGERS.contains(&what)
                && !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        })
    })
}

/// A rule's `applies_to`, when the map holds it.
fn validate_applies_to(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let entries = fields.get("applies_to").and_then(Value::as_array);
    entries
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, e)| e.as_str().is_some_and(|e| !trigger_ok(e)))
        .map(|(i, _)| {
            bad(
                format!("{path}/applies_to/{i}"),
                "an entry is op:, kind:, field: or tag: and a name, parts joined by +",
            )
            .fix("op:close+kind:build")
        })
        .collect()
}

/// A note's own checks, on whatever of its fields the map holds: a title of
/// one line and a body that is not blank. `author` is no field: it is
/// computed, and a caller who sends it is refused as for any computed field.
fn validate_note(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    if fields
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|s| s.contains(['\n', '\r']))
    {
        out.push(bad(format!("{path}/title"), "title is one line").fix("put the rest in body"));
    }
    if fields
        .get("body")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().is_empty())
    {
        out.push(bad(format!("{path}/body"), "body must not be blank"));
    }
    out
}

/// A mark's own checks, on whatever of its fields the map holds ([`mark`]).
fn validate_mark(fields: &FieldMap, path: &str) -> Vec<Problem> {
    mark::check(fields)
        .into_iter()
        .map(|(key, msg)| bad(format!("{path}/{key}"), msg))
        .collect()
}

/// The addresses and the login of a device end up in an `ssh` call: only
/// characters a host name, an IP address or a login name has.
fn validate_device(fields: &FieldMap, path: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let ok = |s: &str, more: &str| {
        s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == ':' || c == '_')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    for (i, a) in fields
        .get("addresses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !a.as_str().is_some_and(|s| ok(s, ".-:_")) {
            out.push(bad(
                format!("{path}/addresses/{i}"),
                "an address is a host name or an IP address, with no port, login or spaces",
            ));
        }
    }
    for (i, k) in fields
        .get("host_keys")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        // two words, so it can never be more than one known-hosts entry
        let good = k
            .as_str()
            .and_then(|s| s.split_once(' '))
            .is_some_and(|(t, v)| {
                (t.starts_with("ssh-") || t.starts_with("ecdsa-"))
                    && ok(t, "-@.")
                    && !v.is_empty()
                    && v.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
            });
        if !good {
            out.push(bad(
                format!("{path}/host_keys/{i}"),
                "a host key is its type and the key, as in ssh_host_ed25519_key.pub",
            ));
        }
    }
    if let Some(l) = fields.get("login").and_then(Value::as_str)
        && !(ok(l, "._-") && l == l.to_ascii_lowercase())
    {
        out.push(bad(
            format!("{path}/login"),
            "a login is lower-case letters, digits, dots, hyphens and underscores",
        ));
    }
    // what goes with what (a pin only on a screen, ...) is rule RC-041: an
    // update's own fields come here alone, without the record's
    if let Some(p) = fields.get("screen_pin").and_then(Value::as_str)
        && !is_screen_pin(p)
    {
        out.push(bad(
            format!("{path}/screen_pin"),
            "a screen pin is the certificate's SHA-256: 64 lower-case hex characters",
        ));
    }
    if let Some(e) = fields.get("ha_entity").and_then(Value::as_str)
        && !is_media_player(e)
    {
        out.push(bad(
            format!("{path}/ha_entity"),
            "a screen's Home Assistant entity is media_player. and lower-case letters, digits and underscores",
        ));
    }
    out
}

/// A TLS certificate's SHA-256 as the TV app logs it: 64 lower-case hex.
pub fn is_screen_pin(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A Home Assistant media player id, the only kind of entity a screen names.
pub fn is_media_player(s: &str) -> bool {
    s.strip_prefix("media_player.").is_some_and(|o| {
        !o.is_empty()
            && o.len() <= 100
            && o.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}

/// When to write a status update, as `@kinds` says it.
const STATUS_UPDATE_USE: &str = "When Flynn says \"update status\", write one covering what was done since the newest (brief: status_updates)";

/// What `@kinds` says about a person (FT-974).
const PERSON_USE: &str = "full_name and private_notes are masked to agents on every read, even the agent that wrote them, and find text does not search them: write-only for agents. Look a person up by id or by relation, and ask Flynn for the rest";

/// What `@kinds` says about a note.
const NOTE_USE: &str = "author is set by the server (flynn or the agent); an agent writing for Flynn sets for: flynn; an agent never changes the title or body of Flynn's note (RL-18)";

/// The one field that names an item of each kind in a compact row.
fn title_field(kind: &str) -> &'static str {
    match kind {
        RULE | OPEN_LOOP => "text",
        CHECKPOINT => "summary",
        HANDOFF => "objective",
        MARK => "target",
        INSTRUCTION => "code",
        PERSON => "full_name",
        SERVICE | DEVICE | PROCEDURE => "name",
        _ => "title",
    }
}

impl Schema for RecordSchema {
    fn name(&self) -> &str {
        "records/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    /// Decisions and the rest use the standard link table (`supersedes`,
    /// `references`, `relates`); status updates add `follows`.
    fn link_types(&self) -> &[LinkType] {
        &self.links
    }
    /// A status update is linked to what its text and `items` name (FT-2023).
    fn derived_links(&self, kind: &KindSpec, fields: &FieldMap) -> Vec<(&'static str, String)> {
        if kind.name != STATUS_UPDATE {
            return Vec::new();
        }
        let text = |k: &str| fields.get(k).and_then(Value::as_str);
        let items = fields.get("items").and_then(Value::as_array);
        mentions::links(
            ["title", "body"]
                .into_iter()
                .filter_map(text)
                .chain(items.into_iter().flatten().filter_map(Value::as_str)),
        )
    }
    fn retract(&self, kind: &KindSpec, was: &FieldMap, now: &mut FieldMap) {
        rules::retract(&kind.name, was, now);
    }
    fn summary_fields(&self) -> &[&str] {
        &["title", "status"]
    }
    fn summary_fields_of(&self, kind: &str) -> Vec<String> {
        let f: &[&str] = match kind {
            DECISION => &["title", "status", "decided_at"],
            LEGACY_DECISION => &["title", "decided_at"],
            RULE => &["code", "strength", "scope", "state", "text"],
            INSTRUCTION => &["file", "code", "state"],
            PROCEDURE => &["name", "version", "state", "digest"],
            CHECKPOINT => &["summary", "project", "by_kind"],
            HANDOFF => &["objective", "receiver", "state"],
            STATUS_UPDATE => &["title", "health"],
            MARK => &["target", "style", "quote"],
            NOTE => &["title", "for", "pinned", "archived"],
            OPEN_LOOP => &["text", "owes", "state"],
            PERSON => &["relation"],
            SERVICE => &["name"],
            DEVICE => &["name", "job", "system"],
            _ => &["title"],
        };
        f.iter().map(|s| (*s).to_owned()).collect()
    }
    fn waives(&self, kind: &KindSpec, field: &str, fields: &FieldMap) -> bool {
        kind.name == STATUS_UPDATE && field == "body" && has_range(fields)
    }
    fn validate(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        let mut out = self.validate_set(kind, fields, path);
        // an update that drops the range must not leave the item with neither
        if kind.name == STATUS_UPDATE && !fields.contains_key("body") && !has_range(fields) {
            out.push(bad(
                format!("{path}/body"),
                format!("body is required for kind {STATUS_UPDATE}"),
            ));
        }
        out
    }
    fn validate_set(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Problem> {
        if kind.name == PROCEDURE {
            return validate_procedure(fields, path);
        }
        if kind.name == STATUS_UPDATE {
            return validate_status_update(fields, path);
        }
        if kind.name == MARK {
            return validate_mark(fields, path);
        }
        if kind.name == NOTE {
            return validate_note(fields, path);
        }
        if kind.name == DEVICE {
            let p = validate_device(fields, path);
            if !p.is_empty() {
                return p;
            }
        }
        let key = title_field(&kind.name);
        let blank = fields
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().is_empty());
        let mut out = match kind.name.as_str() {
            HANDOFF => validate_handoff(fields, path),
            RULE => validate_applies_to(fields, path),
            _ => Vec::new(),
        };
        if blank {
            out.push(bad(
                format!("{path}/{key}"),
                format!("{key} must not be blank"),
            ));
        }
        out
    }
    /// Only kinds a person types by hand look for likely duplicates:
    /// checkpoints, instructions and imported text repeat on purpose, and a
    /// person's name stays out of warnings.
    fn text_key(&self, kind: &KindSpec, fields: &FieldMap) -> Option<String> {
        match kind.name.as_str() {
            DECISION | RULE | OPEN_LOOP | SERVICE | DEVICE => fields
                .get(title_field(&kind.name))
                .and_then(Value::as_str)
                .map(str::to_owned),
            _ => None,
        }
    }
    fn create_defaults(&self, kind: &KindSpec) -> FieldMap {
        let mut m = FieldMap::new();
        match kind.name.as_str() {
            DECISION => {
                m.insert("status".into(), json!(DECISION_STATUSES[0]));
            }
            RULE | INSTRUCTION => {
                m.insert("state".into(), json!(RULE_STATES[0]));
                m.insert("goes_live".into(), json!(GOES_LIVE[0]));
            }
            PROCEDURE => {
                m.insert("state".into(), json!(PROCEDURE_STATES[0]));
            }
            HANDOFF => {
                m.insert("state".into(), json!(HANDOFF_STATES[0]));
            }
            OPEN_LOOP => {
                m.insert("state".into(), json!(LOOP_STATES[0]));
            }
            DEVICE => {
                m.insert("state".into(), json!(DEVICE_STATES[0]));
            }
            _ => {}
        }
        m
    }
    fn append_only(&self, kind: &str) -> bool {
        kinds::is_append_only(kind)
    }
    /// A status update or a handoff can be corrected later, but writing one
    /// touches nothing else: `apply` takes the create with no plan.
    fn stands_alone(&self, kind: &str) -> bool {
        self.append_only(kind) || kind == STATUS_UPDATE || kind == HANDOFF || kind == MARK
    }
    /// A quick note: `{"op":"capture","as":"note","body":"..."}` (FT-861).
    /// The default capture stays the tickets' idea.
    fn capture_kinds(&self) -> Vec<&str> {
        vec![NOTE]
    }
    /// A note's `author`: `flynn` or the writing agent, from the ledger.
    fn computed_fields(&self) -> Vec<String> {
        vec!["author".to_owned()]
    }
    fn computes(&self, kind: &str, field: &str) -> bool {
        kind == NOTE && field == "author"
    }
    fn computed(&self, view: &View, it: &ItemState, _now: i64) -> FieldMap {
        let mut m = FieldMap::new();
        if it.kind == NOTE {
            m.insert("author".into(), json!(note_author(view, it)));
        }
        m
    }
    /// FT-1125: a status update that puts work off with no ticket gets a
    /// warning (never a refusal) naming the lines.
    fn create_warnings(&self, kind: &KindSpec, fields: &FieldMap, path: &str) -> Vec<Warning> {
        if kind.name != STATUS_UPDATE {
            return Vec::new();
        }
        let lines = promises::later_lines(
            fields
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if lines.is_empty() {
            return Vec::new();
        }
        vec![Warning::new(
            format!("{path}/body"),
            "promise_without_ticket",
            promises::later_message(&lines),
        )]
    }
    /// FT-1125: open loops past their due date head the brief.
    fn brief(&self, view: &View, now: i64, limit: usize, _since: Option<u64>) -> FieldMap {
        let mut m = FieldMap::new();
        let rows = promises::overdue_loops(view, now, self.zone.as_ref());
        if !rows.is_empty() {
            m.insert("overdue_loops_total".into(), json!(rows.len()));
            m.insert(
                "overdue_loops".into(),
                json!(rows.into_iter().take(limit).collect::<Vec<_>>()),
            );
        }
        m
    }
    /// A mark never shows in a change feed (FT-715).
    fn quiet(&self, kind: &str) -> bool {
        kind == MARK
    }
    /// Records are read with their kind named (`find {"kinds":["rule"]}`):
    /// the ticket views list tickets only, and the brief serves records
    /// through its own sections (the next work package).
    fn listed(&self, _kind: &str) -> bool {
        false
    }
    /// A rejected or withdrawn decision counts as closed in a read's state;
    /// a decided one is in force and stays open (FT-904). An open loop whose
    /// own `state` is closed or handed_back is closed too, so
    /// `find state:open` leaves it out (FT-1211).
    fn settled(&self, _view: &View, it: &ItemState) -> bool {
        match it.kind.as_str() {
            DECISION => matches!(
                it.fields.get("status").and_then(Value::as_str),
                Some("rejected" | "withdrawn")
            ),
            OPEN_LOOP => matches!(
                it.fields.get("state").and_then(Value::as_str),
                Some("closed" | "handed_back")
            ),
            _ => false,
        }
    }
    /// The records' own rows of `@kinds`; the registry joins them to the
    /// ticket rows.
    fn registry(&self, _view: &View, _now: i64, name: &str) -> Option<Value> {
        if name != "@kinds" {
            return None;
        }
        let rows: Vec<Value> = self
            .kinds
            .iter()
            .map(|k| {
                let ty = type_of(&k.name).unwrap_or("");
                let mut row = json!({
                    "kind": k.name,
                    "prefix": k.prefix,
                    "type": ty,
                    "class": class_of(ty),
                    "append_only": kinds::is_append_only(&k.name),
                    "fields": k.fields.iter().map(|f| if f.required { format!("{}*", f.name) } else { f.name.clone() }).collect::<Vec<_>>(),
                });
                if k.name == STATUS_UPDATE {
                    row["use"] = json!(STATUS_UPDATE_USE);
                }
                if k.name == PERSON {
                    row["use"] = json!(PERSON_USE);
                }
                if k.name == NOTE {
                    row["computed"] = json!(["author"]);
                    row["use"] = json!(NOTE_USE);
                }
                row
            })
            .collect();
        Some(json!({ "kinds": rows }))
    }
    fn describe(&self) -> String {
        format!(
            "Model {}. Records, read with find {{kinds:[..]}}: decision F-N (title*, status, words, words_label, reading, body; keeps its number, shown F-058), legacy_decision D-N (append-only), rule RL-N (applies_to) and instruction IN-N (proposed until the owner confirms), procedure PRC-N (a skill: files as blobs; op propose, live on the owner's confirm; get @skill/<name>), checkpoint and handoff CP-N (a handoff: objective*, remaining*/receiver*, established/constraints as lists of strings, claim, worktree, branch, cursor, state; a work order adds item, role, model, paths, orders, returned; link it to its ticket with references), mark MK-N (Flynn's own highlights and notes on GEM pages: target*, style*, quote, before, after, section, note; only Flynn writes one, never shown in changes or the brief; read with find {{kinds:[\"mark\"]}}), note NT-N (title, body*, tags, for; an agent never edits Flynn's title or body), status_update SU-N (title*, body*, health, items, judgement, from_m, to_m; send body for now; when Flynn says \"update status\", cover what is new since the newest in status_updates, in one call: apply {{\"ops\":[{{\"op\":\"create\",\"kind\":\"status_update\",\"fields\":{{..}}}}]}}), open_loop OL-N, person PE-N, service SV-N, device DV-N. Flat fields; get @kinds shows each kind's fields.",
            self.name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_stays_small() {
        let d = RecordSchema::default().describe();
        assert!(d.len() < 1300, "describe is {} bytes", d.len());
    }

    #[test]
    fn the_registry_row_of_every_kind_names_its_type() {
        let s = RecordSchema::default();
        let r = s.registry(&View::default(), 0, "@kinds").unwrap();
        let rows = r["kinds"].as_array().unwrap();
        assert_eq!(rows.len(), s.kinds().len());
        for row in rows {
            assert!(
                RECORD_TYPES.contains(&row["type"].as_str().unwrap()),
                "{row}"
            );
        }
        assert!(s.registry(&View::default(), 0, "@tags").is_none());
        assert!(s.registries().is_empty());
    }

    #[test]
    fn a_screen_pin_and_entity_are_checked() {
        let pin = "0123456789abcdef".repeat(4);
        let fields = |extra: Value| -> FieldMap {
            let mut m: FieldMap = json!({"name": "TV"})
                .as_object()
                .unwrap()
                .clone()
                .into_iter()
                .collect();
            m.extend(extra.as_object().unwrap().clone());
            m
        };
        let ok = fields(
            json!({"reach": "screen", "screen_pin": pin, "ha_entity": "media_player.fire_tv_1"}),
        );
        assert!(validate_device(&ok, "/f").is_empty());
        for bad in [
            json!({"screen_pin": "0123456789ABCDEF".repeat(4)}),
            json!({"screen_pin": "abc"}),
            json!({"screen_pin": format!("{pin}0")}),
            json!({"ha_entity": "light.kitchen"}),
            json!({"ha_entity": "media_player."}),
            json!({"ha_entity": "media_player.TV"}),
            json!({"ha_entity": "media_player.tv;rm"}),
        ] {
            let k = bad.as_object().unwrap().keys().next().unwrap().clone();
            let mut b = bad.clone();
            b["reach"] = json!("screen");
            let p = validate_device(&fields(b), "/f");
            assert_eq!(p.len(), 1, "{bad}");
            assert_eq!(p[0].path, format!("/f/{k}"), "{bad}");
        }
    }
}
