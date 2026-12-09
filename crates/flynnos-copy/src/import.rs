//! The importer: read the checkouts, convert, decide per record (spec 8.3),
//! send numbered batches through plan and apply, keep a state file.
//!
//! Nothing here prints. Errors carry codes and counts, never source text.

use crate::convert::{
    Blocker, Converted, Group, LinkWant, Rec, WordsFile, Zone, convert_all, d_from_fields,
    f_from_fields, instr_from_fields, split_parts,
};
use crate::door::{Door, DoorError};
use crate::report::{Report, RuleLine, Totals};
use crate::source::Source;
use crate::state::{Entry, State};
use crate::util::{self, base64, sha_hex};
use flynnos_mirror::check::compare;
use flynnos_mirror::parse::{parse_d_file, parse_f_file, parse_instructions};
use flynnos_mirror::render::{render_d_file, render_f_file, render_instructions};
use flynnos_mirror::{Fidelity, InstrFile};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Most ops in one batch (the server's limit).
pub const MAX_OPS: usize = 200;
/// Most creates in one batch (the planner's `MAX_CREATES`, 50).
pub const MAX_CREATES: usize = 50;
/// Most links in one batch (the planner's `MAX_LINKS`, 100; a create's own links
/// count too).
pub const MAX_LINKS: usize = 100;
/// Most bytes of ops JSON in one batch.
pub const MAX_BATCH_BYTES: usize = 512 * 1024;
/// Server problems kept in a dry-run check failure.
const MAX_DETAIL_PROBLEMS: usize = 3;
/// Characters kept of one server message or fix.
const MAX_DETAIL_CHARS: usize = 200;
/// Most files in one `upload` call.
pub const MAX_UPLOAD_FILES: usize = 20;

#[derive(Debug, Clone)]
pub struct Opts {
    pub dry_run: bool,
    pub zone: Zone,
    /// `YYYY-MM-DD`, for the report heading.
    pub date: String,
    /// Required to apply; a dry run reads it when it exists.
    pub state_path: Option<PathBuf>,
}

/// Why a run stopped. No variant carries source text.
#[derive(Debug)]
pub enum ImportError {
    Io(&'static str),
    Door(DoorError),
    /// The server refused a call: its code and the argument paths.
    Tool {
        tool: String,
        code: String,
        paths: Vec<String>,
        /// The server's own problem text (first few, cut short), for the
        /// report file only; never printed to stdout.
        detail: String,
    },
    /// The reply did not have the expected shape.
    Shape(&'static str),
    /// Blockers exist; nothing was applied.
    Blocked(usize),
    /// A series did not get the numbers the repo has.
    IdsMoved {
        series: char,
    },
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Io(w) => write!(f, "i/o error: {w}"),
            ImportError::Door(e) => write!(f, "{e}"),
            ImportError::Tool {
                tool, code, paths, ..
            } => {
                write!(f, "{tool} refused: {code} at {}", paths.join(", "))
            }
            ImportError::Shape(w) => write!(f, "unexpected reply: {w}"),
            ImportError::Blocked(n) => write!(f, "{n} blocker(s); nothing applied"),
            ImportError::IdsMoved { series } => {
                write!(
                    f,
                    "ids moved: series {series} does not number as the repo does"
                )
            }
        }
    }
}

impl std::error::Error for ImportError {}

impl From<DoorError> for ImportError {
    fn from(e: DoorError) -> Self {
        ImportError::Door(e)
    }
}

// ------------------------------------------------------------- client

struct Client<'a> {
    door: &'a mut dyn Door,
    session: Option<String>,
}

impl Client<'_> {
    fn call(&mut self, tool: &str, mut args: Value) -> Result<Value, ImportError> {
        if let (Some(s), Some(m)) = (&self.session, args.as_object_mut()) {
            m.insert("session".into(), json!(s));
        }
        let r = self.door.call(tool, args)?;
        if r.is_error {
            let e = &r.body["error"];
            let mut paths = Vec::new();
            let mut detail = String::new();
            for k in ["problems", "argument_errors"] {
                for p in e[k].as_array().into_iter().flatten() {
                    let path = p["path"].as_str().or_else(|| p["argument"].as_str());
                    if let Some(path) = path {
                        paths.push(path.to_string());
                    }
                    if paths.len() <= MAX_DETAIL_PROBLEMS {
                        let text = |k: &str| p[k].as_str().unwrap_or("");
                        let mut d = format!(
                            "{}: {}",
                            path.unwrap_or("?"),
                            cut(text("message"), MAX_DETAIL_CHARS)
                        );
                        if !text("fix").is_empty() {
                            d.push_str(&format!(" (fix: {})", cut(text("fix"), MAX_DETAIL_CHARS)));
                        }
                        detail.push_str(&format!(" | {d}"));
                    }
                }
            }
            if detail.is_empty()
                && let Some(m) = e["message"].as_str()
            {
                detail = format!(" | {}", cut(m, MAX_DETAIL_CHARS));
            }
            paths.truncate(5);
            return Err(ImportError::Tool {
                tool: tool.to_string(),
                code: e["code"].as_str().unwrap_or("error").to_string(),
                paths,
                detail,
            });
        }
        Ok(r.body)
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ----------------------------------------------------------- existing

#[derive(Debug, Clone)]
struct Ex {
    id: String,
    v: String,
    hash: Option<String>,
    len: Option<u64>,
}

#[derive(Default)]
struct Existing {
    by_key: BTreeMap<String, Ex>,
    /// Highest number and count per series (`D`, `F`), foreign items too.
    series_max: BTreeMap<char, u32>,
    series_foreign: BTreeMap<char, usize>,
}

fn id_num(id: &str) -> Option<u32> {
    id.split_once('-')?.1.parse().ok()
}

fn find_all(
    c: &mut Client<'_>,
    kind: &str,
    fields: &[&str],
    filter: Option<Value>,
) -> Result<Vec<Value>, ImportError> {
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut q = json!({"kinds": [kind], "state": "any", "fields": fields, "limit": 200});
        if let Some(f) = &filter {
            q["filter"] = f.clone();
        }
        if let Some(cur) = &cursor {
            q["cursor"] = json!(cur);
        }
        let r = c.call("find", json!({"queries": [q], "max_bytes": 200_000}))?;
        let one = &r["results"][0];
        if one.get("error").is_some() {
            return Err(ImportError::Shape("find query refused"));
        }
        rows.extend(one["rows"].as_array().cloned().unwrap_or_default());
        match one["next_cursor"].as_str() {
            Some(n) => cursor = Some(n.to_string()),
            None => return Ok(rows),
        }
    }
}

fn fetch_existing(c: &mut Client<'_>) -> Result<Existing, ImportError> {
    let mut ex = Existing::default();
    let row_ex = |r: &Value| Ex {
        id: r["id"].as_str().unwrap_or("").to_string(),
        v: r["v"].as_str().unwrap_or("").to_string(),
        hash: r["import_hash"].as_str().map(str::to_string),
        len: r["import_len"].as_u64(),
    };
    for (kind, series) in [("legacy_decision", 'D'), ("decision", 'F')] {
        for r in find_all(c, kind, &["import_key", "import_hash"], None)? {
            let id = r["id"].as_str().unwrap_or("");
            if let Some(n) = id_num(id) {
                let m = ex.series_max.entry(series).or_insert(0);
                *m = (*m).max(n);
            }
            match r["import_key"].as_str() {
                Some(k) => {
                    ex.by_key.insert(k.to_string(), row_ex(&r));
                }
                None => *ex.series_foreign.entry(series).or_insert(0) += 1,
            }
        }
    }
    for kind in ["rule", "instruction", "article"] {
        let f = json!({"import_key": {"exists": true}});
        for r in find_all(
            c,
            kind,
            &["import_key", "import_hash", "import_len"],
            Some(f),
        )? {
            if let Some(k) = r["import_key"].as_str() {
                ex.by_key.insert(k.to_string(), row_ex(&r));
            }
        }
    }
    // questions: the key and hash fields; before they existed both rode in
    // origin_note as `import <key> <hash>`, which is still read
    let f = json!({"import_key": {"exists": true}});
    for r in find_all(c, "question", &["import_key", "import_hash"], Some(f))? {
        if let Some(k) = r["import_key"].as_str() {
            ex.by_key.insert(k.to_string(), row_ex(&r));
        }
    }
    let f = json!({"origin_note": {"contains": "import "}});
    for r in find_all(c, "question", &["origin_note", "import_key"], Some(f))? {
        if r["import_key"].as_str().is_some() {
            continue;
        }
        let note = r["origin_note"].as_str().unwrap_or("");
        let mut it = note
            .strip_prefix("import ")
            .unwrap_or("")
            .split_whitespace();
        if let (Some(k), Some(h)) = (it.next(), it.next()) {
            let mut e = row_ex(&r);
            e.hash = Some(h.to_string());
            ex.by_key.insert(k.to_string(), e);
        }
    }
    Ok(ex)
}

// -------------------------------------------------------------- plan

#[derive(Debug, Clone, PartialEq, Eq)]
enum Act {
    New,
    Same,
    Update { id: String, v: String },
    Conflict(&'static str),
}

fn decide(rec: &Rec, ex: Option<&Ex>, st: &State) -> Act {
    let Some(e) = ex else { return Act::New };
    if e.hash.as_deref() == Some(rec.hash.as_str()) {
        return Act::Same;
    }
    match st.records.get(&rec.key) {
        Some(s) if s.id == e.id && s.v == e.v => Act::Update {
            id: e.id.clone(),
            v: e.v.clone(),
        },
        _ => Act::Conflict("changed in FlynnOS since the import wrote it"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WAct {
    New,
    Same,
    Append {
        id: String,
        v: String,
        start: usize,
        next_part: u32,
    },
    Conflict(&'static str),
}

fn decide_words(w: &WordsFile, ex: Option<&Ex>, st: &State) -> WAct {
    let Some(e) = ex else { return WAct::New };
    let (Some(len), Some(hash)) = (e.len, e.hash.as_deref()) else {
        return WAct::Conflict("stored words have no length or hash");
    };
    let len = len as usize;
    let bytes = w.text.as_bytes();
    if bytes.len() < len || sha_hex(&bytes[..len]) != hash {
        return WAct::Conflict("the words file changed; it is not an append");
    }
    if bytes.len() == len {
        return WAct::Same;
    }
    if w.text.get(len..).is_none() {
        return WAct::Conflict("the stored length is not on a character boundary");
    }
    match st.records.get(&w.key) {
        Some(s) if s.id == e.id && s.parts > 0 => WAct::Append {
            id: e.id.clone(),
            v: e.v.clone(),
            start: len,
            next_part: s.parts + 1,
        },
        _ => WAct::Conflict("part count unknown (no state entry)"),
    }
}

/// What to do with every record.
struct Plan<'a> {
    conv: &'a Converted,
    acts: Vec<Act>,
    words: Vec<WAct>,
    links_new: Vec<&'a LinkWant>,
    links_same: usize,
    blockers: Vec<Blocker>,
}

fn build_plan<'a>(conv: &'a Converted, ex: &Existing, st: &State) -> Plan<'a> {
    let acts: Vec<Act> = conv
        .recs
        .iter()
        .map(|r| decide(r, ex.by_key.get(&r.key), st))
        .collect();
    let words = conv
        .words
        .iter()
        .map(|w| decide_words(w, ex.by_key.get(&w.key), st))
        .collect();
    let (links_new, same): (Vec<&LinkWant>, Vec<&LinkWant>) =
        conv.links.iter().partition(|l| !st.links.contains(&l.id()));
    let mut blockers = conv.blockers.clone();
    // numbered series: the new ones must continue the store's numbers
    for (kind, series) in [("legacy_decision", 'D'), ("decision", 'F')] {
        let mut news: Vec<u32> = conv
            .recs
            .iter()
            .zip(&acts)
            .filter(|(r, a)| r.kind == kind && **a == Act::New)
            .filter_map(|(r, _)| r.num)
            .collect();
        news.sort_unstable();
        let first = ex.series_max.get(&series).copied().unwrap_or(0) + 1;
        for (next, n) in (first..).zip(news) {
            if n != next {
                blockers.push(Blocker {
                    at: format!("series {series}"),
                    what: format!("ids moved: the next free number is {next}, the repo has {n}"),
                });
                break;
            }
        }
    }
    Plan {
        conv,
        acts,
        words,
        links_new,
        links_same: same.len(),
        blockers,
    }
}

// ----------------------------------------------------------- batches

/// The per-op `reason` of an import op: `import: <source path>`, the path
/// being the part of the record key between `<repo>:` and `#<anchor>`.
pub fn reason_of(key: &str) -> String {
    let rest = key.split_once(':').map_or(key, |(_, p)| p);
    let path = rest.split('#').next().unwrap_or(rest);
    format!("import: {}", util::clip(path, 400))
}

fn create_op(rec: &Rec, handle: &str) -> Value {
    json!({"op": "create", "kind": rec.kind, "as": handle, "fields": rec.fields,
        "reason": reason_of(&rec.key)})
}

fn update_op(rec: &Rec, id: &str, v: &str) -> Value {
    let mut o = json!({"op": "update", "id": id, "expected_version": v, "set": rec.update_set(),
        "reason": reason_of(&rec.key)});
    let unset = rec.update_unset();
    if !unset.is_empty() {
        o["unset"] = json!(unset);
    }
    o
}

/// What one op counts against the planner's per-batch limits:
/// (creates, links). Every create counts, even a merge-safe one: the importer
/// stays under the limits without asking the schema.
fn weight(o: &Value) -> (usize, usize) {
    match o["op"].as_str() {
        Some("create") => (1, o["links"].as_array().map_or(0, Vec::len)),
        Some("ask") => (1, o["on"].as_array().map_or(0, Vec::len)),
        Some("link") => (0, 1),
        _ => (0, 0),
    }
}

/// Split ops into batches that stay within the server's per-batch limits:
/// [`MAX_OPS`] ops, [`MAX_CREATES`] creates, [`MAX_LINKS`] links and
/// [`MAX_BATCH_BYTES`]. A group is never split.
fn chunk(groups: Vec<Vec<Value>>) -> Vec<Vec<Value>> {
    let mut out: Vec<Vec<Value>> = Vec::new();
    let mut cur: Vec<Value> = Vec::new();
    let (mut bytes, mut creates, mut links) = (0, 0, 0);
    for g in groups {
        let gb: usize = g.iter().map(|o| o.to_string().len()).sum();
        let (gc, gl) = g
            .iter()
            .map(weight)
            .fold((0, 0), |a, w| (a.0 + w.0, a.1 + w.1));
        if !cur.is_empty()
            && (cur.len() + g.len() > MAX_OPS
                || bytes + gb > MAX_BATCH_BYTES
                || creates + gc > MAX_CREATES
                || links + gl > MAX_LINKS)
        {
            out.push(std::mem::take(&mut cur));
            (bytes, creates, links) = (0, 0, 0);
        }
        cur.extend(g);
        bytes += gb;
        creates += gc;
        links += gl;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The `idempotency_key` of a batch: a hash of its ops.
pub fn batch_key(ops: &[Value]) -> String {
    let h = sha_hex(Value::Array(ops.to_vec()).to_string().as_bytes());
    format!("imp-{}", &h[..16])
}

/// What one batch sent: the handle to key map, and the keys it updated.
struct Sent {
    ops: Vec<Value>,
    handles: Vec<(String, String)>,
    updates: Vec<String>,
    expect: Vec<(String, String)>,
}

/// Stage batches for the records of `groups`, creates in number order.
fn rec_batches(plan: &Plan<'_>, groups: &[Group]) -> Vec<Sent> {
    let mut idx: Vec<usize> = (0..plan.conv.recs.len())
        .filter(|i| groups.contains(&plan.conv.recs[*i].group))
        .collect();
    idx.sort_by_key(|i| (plan.conv.recs[*i].num.unwrap_or(0), *i));
    let mut groups_ops: Vec<Vec<Value>> = Vec::new();
    type Meta = (
        Option<(String, String)>,
        Option<String>,
        Option<(String, String)>,
    );
    let mut meta: Vec<Meta> = Vec::new();
    let mut n = 0;
    // updates first, then creates (which carry the numbering)
    for i in &idx {
        if let Act::Update { id, v } = &plan.acts[*i] {
            let r = &plan.conv.recs[*i];
            groups_ops.push(vec![update_op(r, id, v)]);
            meta.push((None, Some(r.key.clone()), None));
        }
    }
    for i in &idx {
        if plan.acts[*i] == Act::New {
            let r = &plan.conv.recs[*i];
            let h = format!("$c{n}");
            n += 1;
            groups_ops.push(vec![create_op(r, &h)]);
            let expect = r.num.map(|k| {
                let p = if r.kind == "decision" { 'F' } else { 'D' };
                (h.clone(), format!("{p}-{k:03}"))
            });
            meta.push((Some((h, r.key.clone())), None, expect));
        }
    }
    // re-chunk, keeping the meta in step (one op per group here)
    let batches = chunk(groups_ops.clone());
    let mut out = Vec::new();
    let mut at = 0;
    for b in batches {
        let mut s = Sent {
            ops: b.clone(),
            handles: Vec::new(),
            updates: Vec::new(),
            expect: Vec::new(),
        };
        for _ in &b {
            let (h, u, e) = &meta[at];
            if let Some(h) = h {
                s.handles.push(h.clone());
            }
            if let Some(u) = u {
                s.updates.push(u.clone());
            }
            if let Some(e) = e {
                s.expect.push(e.clone());
            }
            at += 1;
        }
        out.push(s);
    }
    out
}

fn words_fields(w: &WordsFile, len: usize) -> Map<String, Value> {
    let mut f = Map::new();
    f.insert("title".into(), json!(w.title));
    f.insert("type".into(), json!("words"));
    f.insert("file".into(), json!(w.file));
    if let Some(d) = &w.said_on {
        f.insert("said_on".into(), json!(d));
    }
    f.insert("label".into(), json!("relayed"));
    f.insert("import_key".into(), json!(w.key));
    f.insert(
        "import_hash".into(),
        json!(sha_hex(&w.text.as_bytes()[..len])),
    );
    f.insert("import_len".into(), json!(len));
    f
}

fn part_name(file: &str, n: u32) -> String {
    format!("{file}.part-{n:03}")
}

// -------------------------------------------------------- the run

/// What a run produced.
pub struct Outcome {
    pub report: Report,
    /// Ops sent (0 on a dry run, and on a second run over the same tree).
    pub ops_sent: usize,
    pub batches: usize,
}

fn touched(body: &Value) -> BTreeMap<String, String> {
    body["data"]["touched"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some((
                        t["id"].as_str()?.to_string(),
                        t["version"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn send(c: &mut Client<'_>, ops: &[Value]) -> Result<Value, ImportError> {
    let p = c.call("plan", json!({"ops": ops}))?;
    let id = p["plan_id"]
        .as_str()
        .ok_or(ImportError::Shape("plan has no plan_id"))?
        .to_string();
    c.call(
        "apply",
        json!({"plan_id": id, "idempotency_key": batch_key(ops)}),
    )
}

fn bump_versions(st: &mut State, t: &BTreeMap<String, String>) {
    for e in st.records.values_mut() {
        if let Some(v) = t.get(&e.id) {
            e.v = v.clone();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_rec_batches(
    c: &mut Client<'_>,
    st: &mut State,
    ids: &mut BTreeMap<String, String>,
    batches: Vec<Sent>,
    ex: &Existing,
    save: &dyn Fn(&State) -> Result<(), ImportError>,
    series: Option<char>,
    n_ops: &mut usize,
    n_batches: &mut usize,
) -> Result<(), ImportError> {
    for b in batches {
        let r = send(c, &b.ops)?;
        *n_ops += b.ops.len();
        *n_batches += 1;
        let created = &r["data"]["created"];
        let t = touched(&r);
        for (h, id) in &b.expect {
            if created[h].as_str() != Some(id.as_str()) {
                return Err(ImportError::IdsMoved {
                    series: series.unwrap_or('?'),
                });
            }
        }
        for (h, key) in &b.handles {
            let id = created[h]
                .as_str()
                .ok_or(ImportError::Shape("created has no handle"))?
                .to_string();
            let v = t.get(&id).cloned().unwrap_or_default();
            ids.insert(key.clone(), id.clone());
            st.records.insert(key.clone(), Entry { id, v, parts: 0 });
        }
        for key in &b.updates {
            if let Some(e) = ex.by_key.get(key) {
                let v = t.get(&e.id).cloned().unwrap_or_default();
                let parts = st.records.get(key).map_or(0, |s| s.parts);
                st.records.insert(
                    key.clone(),
                    Entry {
                        id: e.id.clone(),
                        v,
                        parts,
                    },
                );
            }
        }
        bump_versions(st, &t);
        save(st)?;
    }
    Ok(())
}

fn run_words(
    c: &mut Client<'_>,
    st: &mut State,
    plan: &Plan<'_>,
    ids: &mut BTreeMap<String, String>,
    save: &dyn Fn(&State) -> Result<(), ImportError>,
    n_ops: &mut usize,
    n_batches: &mut usize,
) -> Result<(), ImportError> {
    // (key, part number, filename, text)
    struct Up<'t> {
        key: String,
        file: String,
        text: &'t str,
    }
    let mut ups: Vec<Up<'_>> = Vec::new();
    for (w, a) in plan.conv.words.iter().zip(&plan.words) {
        match a {
            WAct::New => {
                for (i, p) in split_parts(&w.text).into_iter().enumerate() {
                    ups.push(Up {
                        key: w.key.clone(),
                        file: part_name(&w.file, i as u32 + 1),
                        text: p,
                    });
                }
            }
            WAct::Append {
                start, next_part, ..
            } => {
                for (i, p) in split_parts(&w.text[*start..]).into_iter().enumerate() {
                    ups.push(Up {
                        key: w.key.clone(),
                        file: part_name(&w.file, next_part + i as u32),
                        text: p,
                    });
                }
            }
            _ => {}
        }
    }
    if ups.is_empty() {
        return Ok(());
    }
    let mut blobs: BTreeMap<String, String> = BTreeMap::new();
    for chunk in ups.chunks(MAX_UPLOAD_FILES) {
        let files: Vec<Value> = chunk
            .iter()
            .map(|u| json!({"base64": base64(u.text.as_bytes()), "filename": u.file}))
            .collect();
        let key_src: String = chunk.iter().map(|u| sha_hex(u.text.as_bytes())).collect();
        let r = c.call(
            "upload",
            json!({"files": files, "idempotency_key": format!("imp-up-{}", &sha_hex(key_src.as_bytes())[..16])}),
        )?;
        let got = r["data"]["blobs"]
            .as_array()
            .ok_or(ImportError::Shape("upload has no blobs"))?;
        if got.len() != chunk.len() {
            return Err(ImportError::Shape("upload answered a different count"));
        }
        for (u, b) in chunk.iter().zip(got) {
            let id = b["blob"]
                .as_str()
                .ok_or(ImportError::Shape("blob id missing"))?;
            blobs.insert(format!("{}|{}", u.key, u.file), id.to_string());
        }
    }
    // one group of ops per file, so a file's parts land together
    let mut groups: Vec<Vec<Value>> = Vec::new();
    let mut meta: Vec<(String, Option<String>, usize, bool)> = Vec::new();
    let mut n = 0;
    for (w, a) in plan.conv.words.iter().zip(&plan.words) {
        match a {
            WAct::New => {
                let parts = split_parts(&w.text);
                let h = format!("$w{n}");
                n += 1;
                let why = reason_of(&w.key);
                let mut g = vec![json!({"op": "create", "kind": "article", "as": h,
                    "fields": words_fields(w, w.text.len()), "reason": why})];
                for i in 0..parts.len() {
                    let fname = part_name(&w.file, i as u32 + 1);
                    g.push(json!({"op": "attach", "id": h, "reason": why,
                        "blob": blobs[&format!("{}|{}", w.key, fname)], "filename": fname}));
                }
                groups.push(g);
                meta.push((w.key.clone(), Some(h), parts.len(), true));
            }
            WAct::Append {
                id,
                v,
                start,
                next_part,
            } => {
                let parts = split_parts(&w.text[*start..]);
                let mut f = Map::new();
                let full = words_fields(w, w.text.len());
                f.insert("import_hash".into(), full["import_hash"].clone());
                f.insert("import_len".into(), full["import_len"].clone());
                let why = reason_of(&w.key);
                let mut g = vec![
                    json!({"op": "update", "id": id, "expected_version": v, "set": f, "reason": why}),
                ];
                for i in 0..parts.len() {
                    let fname = part_name(&w.file, next_part + i as u32);
                    g.push(json!({"op": "attach", "id": id, "reason": why,
                        "blob": blobs[&format!("{}|{}", w.key, fname)], "filename": fname}));
                }
                groups.push(g);
                meta.push((w.key.clone(), None, parts.len(), false));
            }
            _ => {}
        }
    }
    // chunking keeps each file's group whole; map batches back to files
    let mut at = 0;
    let all_groups = groups.clone();
    for b in chunk(groups) {
        let r = send(c, &b)?;
        *n_ops += b.len();
        *n_batches += 1;
        let t = touched(&r);
        let mut used = 0;
        while used < b.len() {
            let (key, handle, parts, is_new) = &meta[at];
            used += all_groups[at].len();
            if *is_new {
                let h = handle.clone().unwrap_or_default();
                let id = r["data"]["created"][&h]
                    .as_str()
                    .ok_or(ImportError::Shape("created has no handle"))?
                    .to_string();
                ids.insert(key.clone(), id.clone());
                st.records.insert(
                    key.clone(),
                    Entry {
                        id,
                        v: String::new(),
                        parts: *parts as u32,
                    },
                );
            } else if let Some(e) = st.records.get_mut(key) {
                e.parts += *parts as u32;
            }
            at += 1;
        }
        // versions after the batch, for every record the state knows
        for e in st.records.values_mut() {
            if let Some(v) = t.get(&e.id) {
                e.v = v.clone();
            }
        }
        save(st)?;
    }
    Ok(())
}

fn run_links(
    c: &mut Client<'_>,
    st: &mut State,
    plan: &Plan<'_>,
    ids: &BTreeMap<String, String>,
    save: &dyn Fn(&State) -> Result<(), ImportError>,
    n_ops: &mut usize,
    n_batches: &mut usize,
) -> Result<usize, ImportError> {
    let mut ops = Vec::new();
    let mut wants = Vec::new();
    let mut skipped = 0;
    for l in &plan.links_new {
        let (Some(a), Some(b)) = (ids.get(&l.from), ids.get(&l.to)) else {
            skipped += 1;
            continue;
        };
        let mut o = json!({"op": "link", "from": a, "type": l.ty, "to": b,
            "reason": reason_of(&l.from)});
        if let Some(n) = &l.note {
            o["note"] = json!(n);
        }
        ops.push(vec![o]);
        wants.push(l.id());
    }
    let mut at = 0;
    for b in chunk(ops) {
        let r = send(c, &b)?;
        *n_ops += b.len();
        *n_batches += 1;
        for w in &wants[at..at + b.len()] {
            st.links.insert(w.clone());
        }
        at += b.len();
        bump_versions(st, &touched(&r));
        save(st)?;
    }
    Ok(skipped)
}

/// The id of every known key: what the store has, then what the state has.
fn id_map(ex: &Existing, st: &State) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = ex
        .by_key
        .iter()
        .map(|(k, e)| (k.clone(), e.id.clone()))
        .collect();
    for (k, e) in &st.records {
        m.entry(k.clone()).or_insert_with(|| e.id.clone());
    }
    m
}

/// Re-render D, F and instruction files from their converted field maps and
/// compare with the render of the parsed file: the conversion must lose
/// nothing.
fn roundtrip(src: &Source, conv: &Converted) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let verdict = |v: flynnos_mirror::Verdict| match v {
        flynnos_mirror::Verdict::Identical => "identical".to_string(),
        flynnos_mirror::Verdict::Formatting(c) => format!("formatting only ({} classes)", c.len()),
        flynnos_mirror::Verdict::Content(d) => {
            format!("content diff ({} lines)", d.lines().count())
        }
    };
    for (path, r) in flynnos_mirror::verify_tree(&src.tree)
        .files
        .iter()
        .map(|f| (&f.path, &f.verdict))
    {
        let label = match r {
            Ok(v) => verdict(v.clone()),
            Err(_) => "parse error".to_string(),
        };
        out.push((format!("{path} (file against its own render)"), label));
    }
    if let Some(Ok(d)) = src
        .tree
        .get(crate::convert::D_PATH)
        .map(|t| parse_d_file(t))
    {
        let recs: Vec<_> = conv
            .recs
            .iter()
            .filter(|r| r.kind == "legacy_decision")
            .filter_map(|r| r.num.map(|n| d_from_fields(n, &r.fields)))
            .collect();
        let mut sorted = recs;
        sorted.sort_by_key(|x| x.file_pos);
        let back = render_d_file(&d.preamble, &sorted);
        let want = render_d_file(&d.preamble, &d.decisions);
        out.push((
            "D records re-rendered".into(),
            verdict(compare(Fidelity::ByteExact, &want, &back)),
        ));
    }
    if let Some(Ok(f)) = src.public_f.as_ref().map(|t| parse_f_file(t)) {
        let recs: Vec<_> = conv
            .recs
            .iter()
            .filter(|r| r.kind == "decision")
            .filter_map(|r| r.num.map(|n| f_from_fields(n, &r.fields)))
            .collect();
        let back = render_f_file(&f.preamble, &recs);
        let want = render_f_file(&f.preamble, &f.decisions);
        out.push((
            "F records re-rendered".into(),
            verdict(compare(Fidelity::ByteExact, &want, &back)),
        ));
    }
    for fl in InstrFile::ALL {
        if let Some(t) = src.tree.get(fl.name()) {
            let want = render_instructions(&parse_instructions(fl, t));
            let recs: Vec<_> = conv
                .recs
                .iter()
                .filter(|r| {
                    r.kind == "instruction"
                        && r.fields.get("file").and_then(Value::as_str) == Some(fl.name())
                })
                .map(|r| instr_from_fields(fl, &r.fields))
                .collect();
            let back = render_instructions(&recs);
            out.push((
                format!("{} records re-rendered", fl.name()),
                verdict(compare(Fidelity::ByteExact, &want, &back)),
            ));
        }
    }
    out
}

fn totals_of(plan: &Plan<'_>) -> BTreeMap<Group, Totals> {
    let mut m: BTreeMap<Group, Totals> = BTreeMap::new();
    for (r, a) in plan.conv.recs.iter().zip(&plan.acts) {
        let t = m.entry(r.group).or_default();
        match a {
            Act::New => t.new += 1,
            Act::Same => t.same += 1,
            Act::Update { .. } => t.updated += 1,
            Act::Conflict(_) => t.conflicts += 1,
        }
    }
    let t = m.entry(Group::Words).or_default();
    for a in &plan.words {
        match a {
            WAct::New => t.new += 1,
            WAct::Same => t.same += 1,
            WAct::Append { .. } => t.updated += 1,
            WAct::Conflict(_) => t.conflicts += 1,
        }
    }
    let t = m.entry(Group::Links).or_default();
    t.new = plan.links_new.len();
    t.same = plan.links_same;
    for (g, _) in &plan.conv.warnings {
        m.entry(*g).or_default().warnings += 1;
    }
    m
}

fn build_report(
    opts: &Opts,
    src: &Source,
    plan: &Plan<'_>,
    ex: &Existing,
    problems: Vec<String>,
) -> Report {
    let conv = plan.conv;
    let mut rep = Report {
        date: opts.date.clone(),
        dry_run: opts.dry_run,
        totals: totals_of(plan),
        look: conv.look.clone(),
        blockers: plan.blockers.clone(),
        plan_problems: problems,
        roundtrip: roundtrip(src, conv),
        ..Report::default()
    };
    // next free numbers per prefix, for the "id to be"
    let mut next: BTreeMap<&str, u32> = BTreeMap::new();
    for (prefix, kind) in [("RL", "rule"), ("IN", "instruction")] {
        let mx = ex
            .by_key
            .values()
            .filter(|e| e.id.starts_with(&format!("{prefix}-")))
            .filter_map(|e| id_num(&e.id))
            .max()
            .unwrap_or(0);
        let _ = kind;
        next.insert(prefix, mx + 1);
    }
    for (r, a) in conv.recs.iter().zip(&plan.acts) {
        let (id, act) = match a {
            Act::New => {
                let id = match r.kind {
                    "legacy_decision" => format!("D-{:03}", r.num.unwrap_or(0)),
                    "decision" => format!("F-{:03}", r.num.unwrap_or(0)),
                    "rule" | "instruction" => {
                        let p = if r.kind == "rule" { "RL" } else { "IN" };
                        let n = next.get_mut(p).map(|n| {
                            let x = *n;
                            *n += 1;
                            x
                        });
                        format!("{p}-{}", n.unwrap_or(0))
                    }
                    _ => "new".to_string(),
                };
                (id, "new")
            }
            Act::Same => (ex.by_key[&r.key].id.clone(), "unchanged"),
            Act::Update { id, .. } => (id.clone(), "update"),
            Act::Conflict(why) => {
                rep.conflicts.push(format!("{} ({why})", r.key));
                (ex.by_key[&r.key].id.clone(), "conflict")
            }
        };
        if r.kind == "rule" {
            let g = |k: &str| {
                r.fields
                    .get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            rep.rules.push(RuleLine {
                id: id.clone(),
                code: g("code"),
                strength: g("strength"),
                scope: g("scope"),
                text: g("text"),
                decisions: r
                    .fields
                    .get("decisions")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default(),
            });
        }
        if r.kind == "instruction" {
            let g = |k: &str| {
                r.fields
                    .get(k)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let first = g("md").lines().next().unwrap_or("").to_string();
            rep.instrs.push((g("file"), g("code"), first));
        }
        rep.appendix.push((r.key.clone(), id, r.title.clone(), act));
    }
    for (w, a) in conv.words.iter().zip(&plan.words) {
        let (id, act) = match a {
            WAct::New => ("new".to_string(), "new"),
            WAct::Same => (ex.by_key[&w.key].id.clone(), "unchanged"),
            WAct::Append { id, .. } => (id.clone(), "append"),
            WAct::Conflict(why) => {
                rep.conflicts.push(format!("{} ({why})", w.key));
                (ex.by_key[&w.key].id.clone(), "conflict")
            }
        };
        rep.appendix.push((w.key.clone(), id, w.title.clone(), act));
    }
    rep.rules.sort_by_key(|r| u8::from(r.strength != "safety"));
    rep
}

/// Dry-run check: ask the server's own `plan` about every create and update
/// (no uploads, no attaches, no links), so schema problems show up before an
/// apply. Reports codes and paths only.
fn server_check(c: &mut Client<'_>, plan: &Plan<'_>) -> Vec<String> {
    let mut out = Vec::new();
    let mut all: Vec<Sent> = Vec::new();
    all.extend(rec_batches(plan, &Group::ALL));
    for (n, w) in plan.conv.words.iter().zip(&plan.words).enumerate() {
        if matches!(w.1, WAct::New) {
            let o = json!({"op": "create", "kind": "article", "as": format!("$w{n}"),
                "fields": words_fields(w.0, w.0.text.len()), "reason": reason_of(&w.0.key)});
            all.push(Sent {
                ops: vec![o],
                handles: Vec::new(),
                updates: Vec::new(),
                expect: Vec::new(),
            });
        }
    }
    for (i, b) in all.iter().enumerate() {
        if let Err(e) = c.call("plan", json!({"ops": b.ops})) {
            match e {
                ImportError::Tool {
                    code,
                    paths,
                    detail,
                    ..
                } => {
                    out.push(format!("batch {i}: {code} at {}{detail}", paths.join(", ")));
                }
                other => out.push(format!("batch {i}: {other}")),
            }
        }
    }
    out
}

/// Run the import (or its dry run) against `door`.
pub fn run(door: &mut dyn Door, src: &Source, opts: &Opts) -> Result<Outcome, ImportError> {
    let conv = convert_all(src, &opts.zone);
    let mut st = match &opts.state_path {
        Some(p) => State::load(p).map_err(|_| ImportError::Io("state file"))?,
        None => State::default(),
    };
    let mut c = Client {
        door,
        session: None,
    };
    let b = c.call("brief", json!({}))?;
    c.session = b["session"].as_str().map(str::to_string);
    let ex = fetch_existing(&mut c)?;
    let plan = build_plan(&conv, &ex, &st);

    if opts.dry_run {
        let problems = server_check(&mut c, &plan);
        let report = build_report(opts, src, &plan, &ex, problems);
        return Ok(Outcome {
            report,
            ops_sent: 0,
            batches: 0,
        });
    }
    if !plan.blockers.is_empty() {
        return Err(ImportError::Blocked(plan.blockers.len()));
    }
    let state_path = opts
        .state_path
        .clone()
        .ok_or(ImportError::Io("a real import needs --state"))?;
    let save = move |s: &State| {
        s.save(&state_path)
            .map_err(|_| ImportError::Io("state file"))
    };
    let mut ids = id_map(&ex, &st);
    let (mut n_ops, mut n_batches) = (0, 0);

    let stages: [(&[Group], Option<char>); 7] = [
        (&[Group::LegacyDecisions], Some('D')),
        (&[Group::Decisions], Some('F')),
        (&[], None), // words
        (&[Group::Instructions], None),
        (&[Group::Rules], None),
        (&[Group::Archive, Group::Components, Group::Logs], None),
        (&[Group::Questions], None),
    ];
    for (groups, series) in stages {
        if groups.is_empty() {
            run_words(
                &mut c,
                &mut st,
                &plan,
                &mut ids,
                &save,
                &mut n_ops,
                &mut n_batches,
            )?;
            continue;
        }
        let batches = rec_batches(&plan, groups);
        run_rec_batches(
            &mut c,
            &mut st,
            &mut ids,
            batches,
            &ex,
            &save,
            series,
            &mut n_ops,
            &mut n_batches,
        )?;
    }
    let skipped = run_links(
        &mut c,
        &mut st,
        &plan,
        &ids,
        &save,
        &mut n_ops,
        &mut n_batches,
    )?;
    let mut report = build_report(opts, src, &plan, &ex, Vec::new());
    if skipped > 0 {
        report.look.push(format!(
            "{skipped} link(s) skipped: one end is not in FlynnOS"
        ));
    }
    let _ = BTreeSet::<u8>::new();
    Ok(Outcome {
        report,
        ops_sent: n_ops,
        batches: n_batches,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_stay_under_the_create_and_link_limits() {
        let creates: Vec<Vec<Value>> = (0..180)
            .map(|i| {
                vec![json!({"op": "create", "kind": "legacy_decision", "as": format!("$c{i}")})]
            })
            .collect();
        let links: Vec<Vec<Value>> = (0..110)
            .map(|_| vec![json!({"op": "link", "from": "D-1", "type": "references", "to": "D-2"})])
            .collect();
        let bs = chunk(creates);
        assert_eq!(bs.len(), 4);
        assert!(bs.iter().all(|b| b.len() <= MAX_CREATES));
        let bs = chunk(links);
        assert_eq!(bs.len(), 2);
        assert!(bs.iter().all(|b| b.len() <= MAX_LINKS));
    }

    fn find_stub(args: &Value) -> Vec<Value> {
        let q = &args["queries"][0];
        let kinds = q["kinds"][0].as_str().unwrap_or("");
        let f = &q["filter"];
        if kinds != "question" {
            return Vec::new();
        }
        if f.get("import_key").is_some() {
            return vec![json!({"id": "FT-5", "v": "v:3",
                "import_key": "ea:docs/p.md#Q1", "import_hash": "h1"})];
        }
        vec![
            // written in the old form: key and hash ride in origin_note
            json!({"id": "FT-6", "v": "v:1", "origin_note": "import ea:docs/p.md#Q2 h2"}),
            // has both: the fields win
            json!({"id": "FT-5", "v": "v:3", "import_key": "ea:docs/p.md#Q1",
                "origin_note": "import ea:docs/p.md#Q1 stale"}),
        ]
    }

    struct Stub;
    impl Door for Stub {
        fn call(&mut self, _tool: &str, args: Value) -> Result<crate::door::Reply, DoorError> {
            let rows = find_stub(&args);
            Ok(crate::door::Reply {
                body: json!({"results": [{"rows": rows}]}),
                is_error: false,
            })
        }
    }

    /// FT-381a: questions are found by `import_key`/`import_hash`, and the
    /// old `origin_note` form still counts.
    #[test]
    fn questions_are_found_by_their_fields_and_by_the_old_note() {
        let mut door = Stub;
        let mut c = Client {
            door: &mut door,
            session: None,
        };
        let ex = fetch_existing(&mut c).unwrap();
        let new = &ex.by_key["ea:docs/p.md#Q1"];
        assert_eq!((new.id.as_str(), new.hash.as_deref()), ("FT-5", Some("h1")));
        let old = &ex.by_key["ea:docs/p.md#Q2"];
        assert_eq!((old.id.as_str(), old.hash.as_deref()), ("FT-6", Some("h2")));
        assert_eq!(ex.by_key.len(), 2);
    }

    /// FT-383: every import op names its source file as its reason.
    #[test]
    fn reasons_name_the_source_path() {
        assert_eq!(
            reason_of("ea:docs/decisions.md#preamble"),
            "import: docs/decisions.md"
        );
        assert_eq!(reason_of("ea:RULES.md"), "import: RULES.md");
        assert!(
            reason_of(&format!("ea:{}", "p".repeat(900)))
                .chars()
                .count()
                <= 500
        );
        let rec = Rec {
            group: Group::Questions,
            kind: "question",
            key: "ea:docs/p.md#Q1".into(),
            hash: "h".into(),
            title: "t".into(),
            num: None,
            fields: Map::new(),
            create_only: &[],
            optional: &[],
        };
        assert_eq!(create_op(&rec, "$c0")["reason"], "import: docs/p.md");
        assert_eq!(
            update_op(&rec, "FT-1", "v:1")["reason"],
            "import: docs/p.md"
        );
    }
}
