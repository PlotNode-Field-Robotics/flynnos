//! `brief` v2: the orientation call.
//!
//! One brief builds an ordered result (stable block first, so the start of the
//! text is the same from call to call and caches), delivers it to the caller's
//! session (cursor, read log, retractions) and trims it to the caller's token
//! budget. The legacy `brief` keys are all kept; the new sections are additive.
//!
//! Trust boundary: `rules`, `goal` and the card are built only from values the
//! server computes, the owner's configuration ([`BriefCfg`]) and the
//! [`RuleSource`]. No item title, body, comment or tag reaches them. Item text
//! appears only in the rows of the other sections, as data.

use crate::core::{
    BEFORE_FIRST, Core, Ident, first_unseen, head_marker, id_str, marker_text, title_of, vtok,
};
use crate::result::error;
use crate::sessions::READ_LOG_CAP;
use crate::validate::ArgError;
use flynnos_items::canon::sha256_hex;
use flynnos_items::model::{Event, ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_sextant::card::{Card, CardInput, CardKey, CardSafe};
use flynnos_sextant::footer::Safe;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::retract::{self, CheckState};
use flynnos_sextant::rules::{
    NoRules, RuleGaps, RuleRow, RuleSource, RuleStrength, gather, rules_json, rules_v,
};
use flynnos_sextant::{AckResult, Ordered, RClass, Resolved, Retraction};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

/// The brief's result version, first key of every result.
pub const BRIEF_V: &str = "brief/2";
/// How long, and how many, of this session's own releases the brief shows
/// under `you` (FT-1129).
const RELEASED_SHOWN_MS: i64 = 60 * 60_000;
const RELEASED_SHOWN: usize = 3;

/// The bootstrap (wake) version this server expects in `reconcile.wake`.
pub const WAKE_VERSION: &str = "wake-1";
/// `budget` bounds, in approximate tokens.
pub const BUDGET_MIN: usize = 500;
pub const BUDGET_MAX: usize = 50_000;
/// Tokens the rest of the stable block needs beside the model text; the model
/// is cut to a pointer when the budget is under its own size plus this (FT-406).
pub const MODEL_HEADROOM: usize = 300;
/// The pointer in place of a cut model text. It never varies, so the reading
/// side's cached prefix holds past it (FT-1486); a budget that brings the
/// text is in `cut_read.model`, at the end.
const MODEL_CUT: &str = "model cut: get @kinds reads it";
/// Characters of the newest status title a floor budget keeps for the card.
const CARD_TITLE: usize = 60;
/// Retraction rows in one brief, and rows of any other new list.
pub const RETRACTION_ROWS: usize = 20;
/// Field names in one retraction row's `changed`; the rest are a count, so a
/// row that no budget cuts (FT-1661) still has a size limit.
const RETRACTION_CHANGED: usize = 8;
/// Characters of one such name.
const RETRACTION_LABEL: usize = 40;
pub const LIST_ROWS: usize = 20;
/// How a `reconcile.wake` value compares with [`WAKE_VERSION`]: `ok`,
/// `outdated` (a well-formed older version), `unknown` (a well-formed
/// version this server never gave, such as a newer number: FT-1079) or
/// `invalid` (not a `wake-<number>` at all). Only `outdated` lowers health.
pub(crate) fn wake_state_of(w: &str) -> &'static str {
    let num = |s: &str| {
        s.strip_prefix("wake-")
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
    };
    match (num(w), num(WAKE_VERSION)) {
        _ if w == WAKE_VERSION => "ok",
        (Some(n), Some(cur)) if n == cur => "ok",
        (Some(n), Some(cur)) if n < cur => "outdated",
        (Some(_), _) => "unknown",
        _ => "invalid",
    }
}

/// Is this shaped like a retraction id, `r:<seq>:<item id>`?
pub(crate) fn ack_shaped(id: &str) -> bool {
    let mut parts = id.splitn(3, ':');
    parts.next() == Some("r")
        && parts
            .next()
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_some_and(|i| !i.is_empty())
}

/// A focus older than this is not shown in `others` (FT-436).
const FOCUS_STALE_MS: i64 = 2 * 3600 * 1000;
/// Peer rows (`others`) in one brief: the most recently heard, capped so the
/// line stays small in every brief.
pub const PEERS_ROWS: usize = 8;
/// Default window, in minutes, in which another session counts as awake
/// (`[sextant].peers_window_min`). A session is never awake past the sextant's
/// own live limit (30 minutes), so the setting only narrows it.
pub const PEERS_WINDOW_MIN: u32 = 30;
/// How many tickets in `doing` the brief names.
const WORKING_ROWS: usize = 5;
/// How many of them a tight budget leaves: the three the card names.
const WORKING_FLOOR: usize = 3;
/// The `focus_items` rows the budget cutter keeps (FT-886).
const FOCUS_FLOOR: usize = 5;
/// Status updates in one brief (FT-677).
pub const STATUS_ROWS: usize = 3;
/// Characters of body an older status update keeps, and the fewest the newest
/// one keeps under a tight budget.
pub const STATUS_CLIP: usize = 200;
/// The needs-Flynn list is never trimmed below this many rows.
pub const NEEDS_FLOOR: usize = 5;
/// What upload by path means, the same on both doors (FT-902).
pub const PATH_UPLOAD: &str = "upload by path (files on the box, not yours)";

/// The last line of a `mode:"session"` brief (FT-1650).
const SESSION_FULL: &str = "brief without mode, same session, for the full one; rules_v here names rules you only hold part of: do not send it";
/// Characters per token the budget estimator assumes (same as tool-tokens.json).
const CHARS_PER_TOKEN: f64 = 2.19;
/// At most this many `ack` / `check` references are read from one call.
const RECONCILE_CAP: usize = 50;
/// FT-800: the rule text a compact brief keeps, in characters.
pub const RULE_SHORT_CHARS: usize = 60;
/// FT-800: the items a changes digest names.
pub const DIGEST_TOP: usize = 10;

/// Where `brief`'s `kora` block comes from: the daemon's Kora, given now (ms).
pub type KoraBlock = Arc<dyn Fn(i64) -> Value + Send + Sync>;

/// What `get @kora/<path>` reads (FT-1002): the path after `@kora` (empty for
/// the top) and the time now (ms). `None`: nothing there.
pub type KoraRead = Arc<dyn Fn(&str, i64) -> Option<Value> + Send + Sync>;

/// Who is scoring Kora through the MCP (FT-1363). Every part comes from the
/// connection (the transport and its grant), never from an argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KoraCaller {
    pub agent: String,
    pub session: String,
    pub door: String,
}

/// Why Kora refused a scoring plan or apply: an MCP error code and the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KoraRefusal {
    pub code: &'static str,
    pub message: String,
}

/// `plan` with `kora_score` / `kora_miss` ops: the ops, the caller and the
/// time now (ms). Writes nothing; the answer is the plan.
pub type KoraScorePlan =
    Arc<dyn Fn(&Value, &KoraCaller, i64) -> Result<Value, KoraRefusal> + Send + Sync>;

/// `apply` of such a plan: plan id, idempotency key, `expect_rows` (must be
/// the plan's row count), caller, time now (ms).
pub type KoraScoreApply = Arc<
    dyn Fn(&str, &str, Option<u64>, &KoraCaller, i64) -> Result<Value, KoraRefusal> + Send + Sync,
>;

/// Whether an apply of Kora's used, or started to use, this agent's key.
pub type KoraScoreKeyUsed = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// What the owner's configuration gives `brief` (the `[sextant]` section and
/// the card key). The defaults make an absent section behave as specified.
#[derive(Clone)]
pub struct BriefCfg {
    /// Owner text for the card and the `goal` key (cut to 200 characters).
    pub goal: String,
    /// Default `budget`, in tokens.
    pub budget_default: usize,
    /// Shown as `health.gate_mode`, and the freshness gate's mode (`gate.rs`).
    pub gate: GateMode,
    /// Gate: minutes since a session's last brief after which a write is
    /// `stale_time` (`[sextant].stale_after_min`).
    pub stale_after_min: u32,
    /// Gate: events by others since a session's cursor after which a write
    /// is `stale_drift` (`[sextant].stale_after_events`).
    pub stale_after_events: u64,
    /// Gate: agents that are never gated (`[sextant].exempt_agents`).
    pub exempt_agents: Vec<String>,
    /// Public halves of replaced card keys, oldest first, `(kid, base64)`,
    /// served by `get @card`. The daemon fills it from its key files.
    pub prev_keys: Vec<(String, String)>,
    /// Known surface names. Empty: every principal counts as known.
    pub principals: Vec<String>,
    /// Open events by others at which `drift` appears.
    pub drift_quiet: u64,
    /// A session with no call in this many minutes is not listed in `others`
    /// (`[sextant].peers_window_min`).
    pub peers_window_min: u32,
    pub rules: Arc<dyn RuleSource + Send + Sync>,
    /// Which rule scopes each principal gets (`[records].rule_scopes`, C-26):
    /// `(agent, scopes)`. Anyone not listed gets `["all"]`. A rule whose
    /// scope is a project id is added when that project is the `focus`.
    pub rule_scopes: Vec<(String, Vec<String>)>,
    /// Open handoffs older than this many hours read as expired
    /// (`[records].handoff_expire_h`).
    pub handoff_expire_h: u64,
    /// `None`: the card is served unsigned.
    pub card_key: Option<Arc<CardKey>>,
    /// Stage 6: which SSH key is which agent, and what a mismatch does
    /// (`[sextant].ssh_keys`, `[sextant].ssh_identity`).
    pub keys: crate::keyid::KeyTable,
    /// PERISCOPE's saved `state.json` (`[sextant].periscope_state`). When
    /// set and readable, `brief` shows its `github` block. `None`: off.
    pub periscope_state: Option<std::path::PathBuf>,
    /// The Portal origin the MCP Apps cockpit links to
    /// (`[sextant].portal_origin`, FT-477). `None`: no links.
    pub portal_origin: Option<String>,
    /// FT-1130 (Bosun): while more than this many pull requests are open
    /// (PERISCOPE's count), a new claim on a build ticket is refused. `0`:
    /// off.
    pub open_pr_cap: u32,
    /// Kora's short block (FT-793): open incidents, quiet devices, today's
    /// would-haves, given the time now (ms). `None`: no `kora` block.
    pub kora: Option<KoraBlock>,
    /// `get @kora` (FT-1002), read-only. `None`: Kora is off, `@kora` is not found.
    pub kora_read: Option<KoraRead>,
    /// `plan` of Kora scoring ops (FT-1363). `None`: Kora is off.
    pub kora_score_plan: Option<KoraScorePlan>,
    /// `apply` of a Kora scoring plan (FT-1363).
    pub kora_score_apply: Option<KoraScoreApply>,
    /// Whether Kora's scoring holds this (agent, idempotency_key): such a key
    /// is not free for a write of the ledger.
    pub kora_score_key_used: Option<KoraScoreKeyUsed>,
    /// The ticket (`FT-n`) where each applied Kora scoring plan leaves one
    /// comment (agent, session, door, plan digest, counts). Empty: none.
    pub kora_score_log: String,
    /// Session handle to the model hash last sent to it (memory only: after a
    /// restart the model is simply sent again).
    model_sent: Arc<Mutex<HashMap<String, String>>>,
    /// FT-442: session handle to the `rules_v` last sent in full (memory
    /// only: after a restart the rules are simply sent again).
    rules_sent: Arc<Mutex<HashMap<String, String>>>,
    /// FT-1879: the rule gaps at the ledger head they were worked out for.
    pub(crate) gaps_seen: Arc<Mutex<Option<GapsAt>>>,
}

/// The ledger head (`None`: empty) and the rule gaps there.
pub(crate) type GapsAt = (Option<u64>, RuleGaps);

impl Default for BriefCfg {
    fn default() -> Self {
        BriefCfg {
            goal: String::new(),
            budget_default: 8000,
            gate: GateMode::Warn,
            stale_after_min: 240,
            stale_after_events: 200,
            exempt_agents: Vec::new(),
            prev_keys: Vec::new(),
            principals: Vec::new(),
            drift_quiet: flynnos_sextant::footer::DRIFT_QUIET,
            peers_window_min: PEERS_WINDOW_MIN,
            rules: Arc::new(NoRules),
            rule_scopes: default_rule_scopes(),
            handoff_expire_h: 72,
            card_key: None,
            keys: crate::keyid::KeyTable::default(),
            periscope_state: None,
            portal_origin: None,
            open_pr_cap: 0,
            kora: None,
            kora_read: None,
            kora_score_plan: None,
            kora_score_apply: None,
            kora_score_key_used: None,
            kora_score_log: String::new(),
            model_sent: Arc::default(),
            rules_sent: Arc::default(),
            gaps_seen: Arc::default(),
        }
    }
}

/// PERISCOPE's saved state is small; a file larger than this is not read.
pub const MAX_PERISCOPE_STATE: u64 = 16 * 1024 * 1024;

/// PERISCOPE's saved state as text: the file is opened once without
/// following a symlink (and without blocking on a FIFO), must be a regular
/// file by its own metadata, and is read through a limit of
/// [`MAX_PERISCOPE_STATE`] bytes. `None` for anything else.
pub fn read_periscope_state(state: &std::path::Path) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_PERISCOPE_STATE + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_PERISCOPE_STATE {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// The `github` block from PERISCOPE's saved `state.json`: what it noticed
/// since `since_ms`, main's red workflows, the run queue and the open pull
/// requests. `None` when the file is missing, a symlink, not a regular file,
/// too large or not a PERISCOPE state (brief then simply has no `github`
/// block). Repository names are validated and every string cleaned before
/// it is shown.
pub fn github_block(state: &std::path::Path, since_ms: i64, now_ms: i64) -> Option<Value> {
    let v: Value = serde_json::from_str(&read_periscope_state(state)?).ok()?;
    let p = flynnos_periscope::Periscope::from_saved(&v);
    if p.repos().is_empty() {
        return None;
    }
    Some(p.brief_section(since_ms, now_ms, None))
}

/// The most rows `check_live` lists.
pub const CHECK_LIVE_ROWS: usize = 10;

/// Bosun's `check_live` block (FT-1123): the tickets whose merge the
/// deployed build holds (PERISCOPE saw it) and that are still open, so the
/// live check is still due. Each row shows the ticket's own acceptance items
/// that are not ticked yet, as what to check. `None` when there are none.
/// Closing is for an agent or Flynn, after the check.
pub fn check_live_block(
    v: &View,
    schema: &dyn flynnos_items::schema::Schema,
    state: &std::path::Path,
) -> Option<Value> {
    let saved: Value = serde_json::from_str(&read_periscope_state(state)?).ok()?;
    let p = flynnos_periscope::Periscope::from_saved(&saved);
    let mut rows: Vec<(i64, Value)> = Vec::new();
    for t in p.tracks().iter().filter(|t| t.live_ms.is_some()) {
        let Some(it) = parse_id(schema, &t.ticket)
            .ok()
            .and_then(|id| v.items.get(&id))
            .filter(|it| it.closed.is_none() && !it.voided)
        else {
            continue;
        };
        let todo: Vec<String> = it
            .fields
            .get("acceptance")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|a| a["done"] != true)
            .filter_map(|a| a["text"].as_str())
            .take(3)
            .map(flynnos_periscope::clean)
            .collect();
        let live = t.live_ms.unwrap_or(0);
        rows.push((
            live,
            json!({"id": t.ticket, "title": title_of(it),
                   "pr": format!("{}#{}", t.repo, t.pr),
                   "live_at": live, "deployed": t.deployed,
                   "check": todo}),
        ));
    }
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|(at, _)| *at);
    let total = rows.len();
    Some(json!({
        "note": "Bosun: merged and live on ARCADE, not yet checked. Check each, then close it or say what failed. PERISCOPE never closes.",
        "total": total,
        "items": rows.into_iter().take(CHECK_LIVE_ROWS).map(|(_, r)| r).collect::<Vec<_>>(),
    }))
}

/// Whether a ticket's last comment tells whoever reads it to stop or wait
/// (FT-1668): a `WAKE:` condition, "do not restart" anywhere, or the comment
/// or one of its sentences (or relayed quotes) opens with a stop or wait
/// instruction, a short connective before it aside.
fn says_wait(text: &str) -> bool {
    const OPENERS: [&str; 4] = ["stop", "wait", "hold", "pause"];
    const ANYWHERE: [&str; 2] = ["do not restart", "don't restart"];
    const LEAD_INS: [&str; 6] = ["so", "then", "and", "but", "for now", "please"];
    let joins = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    if text.contains("WAKE:") {
        return true;
    }
    let lower = text.to_lowercase();
    let lower = lower.replace(": \"", "\n").replace(": “", "\n");
    lower.split(['.', '!', '?', '\n']).any(|s| {
        let mut s = s.trim_start_matches([' ', '-', '*', '>', '"', '\'', '“']);
        let told = ANYWHERE.iter().any(|w| {
            s.match_indices(w)
                .any(|(i, _)| !s[..i].ends_with(joins) && !s[i + w.len()..].starts_with(joins))
        });
        for w in LEAD_INS {
            let rest = s.strip_prefix(w);
            if let Some(r) = rest.and_then(|r| r.strip_prefix(", ").or(r.strip_prefix(' '))) {
                s = r;
            }
        }
        told || OPENERS
            .iter()
            .any(|w| s.strip_prefix(w).is_some_and(|r| !r.starts_with(joins)))
    })
}

/// Whether the item is told to stop or wait (FT-1668). Its last comment
/// decides, so a later comment un-parks it. A `WAKE:` line in its own text
/// counts only while no comment is newer than the write of that line.
fn parked(v: &View, id: u64) -> bool {
    let wake = |x: &Value| {
        x.as_str()
            .is_some_and(|s| s.lines().any(|l| l.trim_start().starts_with("WAKE:")))
    };
    let last = v
        .comments
        .get(&id)
        .and_then(|l| l.iter().max_by_key(|c| c.seq));
    let wake_at = v
        .items
        .get(&id)
        .filter(|i| i.fields.values().any(wake))
        .and_then(|i| {
            let wrote = i.history.iter().filter(|h| match &h.ev {
                Event::Created { fields, .. } => fields.values().any(wake),
                Event::Patched { set, .. } | Event::KindChanged { set, .. } => {
                    set.values().any(wake)
                }
                _ => false,
            });
            wrote.map(|h| h.seq).max()
        });
    match (last, wake_at) {
        (Some(c), Some(at)) if c.seq <= at => true,
        (None, Some(_)) => true,
        (last, _) => last.is_some_and(|c| says_wait(&c.body)),
    }
}

/// The `next_action` when every ready ticket listed is parked: no claim.
fn nothing_ready() -> Value {
    json!({
        "kind": "wait",
        "why": "nothing is ready: every ready ticket in next is told to stop or wait",
        "steps": ["claim nothing from next; read a ticket's last comment to see what it waits for"],
    })
}

/// Bosun's `next_action` (FT-1132): the one thing this session does next, with
/// the exact steps to resume it. In order: work this session holds a claim
/// on; stalled work whose lease ended with no release; a merge that is live
/// and still to be checked; then the top ready ticket. `None` when there is
/// nothing. It only reads what the brief already holds, so it says nothing
/// the rest of the brief does not.
pub fn next_action(
    you: &[Value],
    stalled: Option<&Value>,
    check_live: Option<&Value>,
    next: &[Value],
) -> Option<Value> {
    let release = "release it with a disposition: done, or waiting with a reason that carries WAKE: <condition> -> <next step>";
    if let Some(c) = you.iter().find(|r| r["type"] == "claim") {
        let items = c["items"].clone();
        let first = items.get(0).and_then(Value::as_str).unwrap_or("the item");
        return Some(json!({
            "kind": "resume",
            "item": first,
            "claim": c["id"],
            "why": "you hold this claim, so the work is yours until you release it",
            "steps": [
                format!("get {{\"ids\":[\"{first}\"],\"view\":\"work\"}}: read it, its links and its last comment"),
                format!("finish the work, sending the claim token ({}); lost it? send your claim call again with the same idempotency_key", c["id"].as_str().unwrap_or("the claim")),
                format!("then {release}"),
            ],
        }));
    }
    if let Some(r) = stalled.and_then(Value::as_array).and_then(|a| a.first()) {
        let id = r["id"].as_str().unwrap_or("the item");
        return Some(json!({
            "kind": "restart",
            "item": id,
            "why": "its lease ended with no release, so it is dropped until someone takes it up",
            "steps": [
                format!("get {{\"ids\":[\"{id}\"],\"view\":\"work\"}} and history: read what was done and the last comment"),
                format!("claim {{\"ids\":[\"{id}\"]}}"),
                format!("finish it, then {release}"),
            ],
        }));
    }
    if let Some(r) = check_live
        .and_then(|c| c["items"].as_array())
        .and_then(|a| a.first())
    {
        let id = r["id"].as_str().unwrap_or("the item");
        return Some(json!({
            "kind": "check_live",
            "item": id,
            "why": "its change is merged and live, and nobody has checked it",
            "steps": [
                format!("check it on the live system, using the acceptance items in check_live for {id}"),
                format!("comment the result on {id}, then close it, or say what failed and reopen the work"),
            ],
        }));
    }
    let r = next.first()?;
    let id = r["id"].as_str().unwrap_or("the item");
    Some(json!({
        "kind": "start",
        "item": id,
        "why": "the top ready ticket by urgency, and nobody holds it",
        "steps": [
            format!("get {{\"ids\":[\"{id}\"],\"view\":\"full\"}}: read it in full, with its comments"),
            format!("claim {{\"ids\":[\"{id}\"]}}, then do the work"),
            format!("{release}"),
        ],
    }))
}

/// The default `[records].rule_scopes`: the Claude surfaces that plan get the
/// `pm` rules, the code surfaces get the `code` rules, everyone else `all`.
pub fn default_rule_scopes() -> Vec<(String, Vec<String>)> {
    let set = |names: &[&str], scopes: &[&str]| -> Vec<(String, Vec<String>)> {
        names
            .iter()
            .map(|n| {
                (
                    (*n).to_owned(),
                    scopes.iter().map(|s| (*s).to_owned()).collect(),
                )
            })
            .collect()
    };
    // FT-881: the remote connector is where PM work is done too
    let mut v = set(
        &["desk-a", "desk-b", "phone", "remote-claude"],
        &["all", "pm"],
    );
    v.extend(set(&["code", "hook", "runner"], &["all", "code"]));
    // by name: the settings file is a JSON object, which reads back sorted
    v.sort();
    v
}

/// The rules of the daemon's own `card.json`: the live, owner-confirmed rule
/// records of scope `all` (the file belongs to no surface in particular).
pub fn card_file_rules(view: &View) -> Vec<RuleRow> {
    scoped_rules(
        gather(&flynnos_records::RecordRules, view),
        &["all".to_owned()],
        None,
    )
}

/// Keep the rows whose scope is one of `scopes`, or is the project id
/// `focus`. The order of `rows` is kept.
pub fn scoped_rules(rows: Vec<RuleRow>, scopes: &[String], focus: Option<&str>) -> Vec<RuleRow> {
    rows.into_iter()
        .filter(|r| scopes.iter().any(|s| s == r.scope()) || focus == Some(r.scope()))
        .collect()
}

impl BriefCfg {
    /// The scopes `agent` gets (`["all"]` for anyone not listed).
    pub fn scopes_for(&self, agent: Option<&str>) -> Vec<String> {
        agent
            .and_then(|a| self.rule_scopes.iter().find(|(n, _)| n == a))
            .map_or_else(|| vec!["all".to_owned()], |(_, s)| s.clone())
    }

    /// The `prov` label of a write under `role` (the role TRON recorded for
    /// it): `owner` for owner proof, `flynn` for the human role, `outside`
    /// for connectors and other outside sources, and `agent` for any agent
    /// role whatever the agent's name (a remote grant, a legacy name or an
    /// unlisted local name). A name that is not on the `[sextant]` principals
    /// list is a health note (`unknown_principal`), never a lower label. A
    /// write with no recorded role reads as an agent write.
    pub fn prov_of(&self, role: Option<&str>, _agent: &str) -> &'static str {
        match role {
            Some("owner") => "owner",
            Some("human") => "flynn",
            Some("connector" | "outside") => "outside",
            _ => "agent",
        }
    }

    /// The goal text, cut to the 200 characters the card allows.
    pub fn with_goal(mut self, goal: &str) -> Self {
        self.goal = goal.chars().filter(|c| !c.is_control()).take(200).collect();
        self
    }
}

/// The longest model name `brief` takes.
const MODEL_MAX: usize = 80;

/// `brief`'s `model` (RL-77): short printable ASCII, single spaces only.
pub(crate) fn claimed_model_arg(args: &Value) -> Result<Option<String>, Box<CallToolResult>> {
    let Some(m) = args.get("model").and_then(Value::as_str) else {
        return Ok(None);
    };
    let ok = !m.is_empty()
        && m.len() <= MODEL_MAX
        && m.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
        && m.split(' ').all(|word| !word.is_empty());
    if ok {
        return Ok(Some(m.to_owned()));
    }
    let message = format!(
        "model: 1 to {MODEL_MAX} printable ASCII characters, no leading, trailing or double spaces; send your model id"
    );
    Err(Box::new(error(
        "invalid_argument",
        message.clone(),
        json!({}),
        &[ArgError {
            argument: "/model".into(),
            code: "invalid_argument",
            message,
        }],
    )))
}

/// One parsed `brief` call.
struct Req {
    since: Option<u64>,
    handle: Option<String>,
    focus: Option<String>,
    /// The model the caller says it is (RL-77), already checked.
    model: Option<String>,
    budget: Option<usize>,
    /// The caller asked for `budget` itself: then the rules count against it
    /// (FT-567). A default or gate budget leaves them outside (C-27).
    budget_given: bool,
    /// The `rules_v` whose full rules the caller says it still holds: when
    /// it is current only the safety rules are sent (FT-565).
    rules_v: Option<String>,
    reconcile: bool,
    ack: Vec<String>,
    check: Vec<String>,
    wake: Option<String>,
    limit: usize,
    /// Built inside a gate refusal: the session it mints and the brief it
    /// records are not the agent orienting first (FT-193).
    by_gate: bool,
}

pub(crate) fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .take(RECONCILE_CAP)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// `health.why` is codes (no spaces), then these plain-words lines.
pub(crate) fn add_limit_lines(why: &mut Value, lines: &[String]) {
    if let Some(a) = why.as_array_mut() {
        a.extend(lines.iter().map(|l| json!(l)));
    }
}

/// The safety-strength rules, which every brief carries.
pub(crate) fn safety_rules(rules: &[RuleRow]) -> Vec<RuleRow> {
    rules
        .iter()
        .filter(|r| r.strength() == RuleStrength::Safety)
        .cloned()
        .collect()
}

/// FT-800: rules as `"<id> <first words>"`, safety first.
fn short_rules(rows: &[RuleRow]) -> Value {
    let mut sorted = rows.to_vec();
    flynnos_sextant::rules::sort_rules(&mut sorted);
    let line = |r: &RuleRow| {
        let mut l = r.card_line(RULE_SHORT_CHARS);
        if r.text().chars().count() > RULE_SHORT_CHARS {
            l.push('…');
        }
        l
    };
    Value::Array(sorted.iter().map(|r| json!(line(r))).collect())
}

/// Put `key` right after `after` (or at the end when `after` is missing).
fn insert_after(o: &mut Ordered, after: &str, key: &str, value: Value) {
    let mut n = Ordered::new();
    let mut put = false;
    let keys: Vec<String> = o.keys().map(str::to_owned).collect();
    for k in keys {
        if k == key {
            continue;
        }
        if let Some(x) = o.get(&k) {
            n.push(k.clone(), x.clone());
        }
        if k == after {
            n.push(key, value.clone());
            put = true;
        }
    }
    if !put {
        n.push(key, value);
    }
    *o = n;
}

/// A budget at or under this is a small one: the rules after the safety
/// ones come as ids alone (FT-887).
const SMALL_BUDGET: usize = 1000;
/// Tokens the `cut` and `cut_read` notes take after the floor trim (FT-887).
const CUT_NOTES_RESERVE: usize = 150;

pub(crate) fn tokens_of(text: &str) -> usize {
    (text.len() as f64 / CHARS_PER_TOKEN).ceil() as usize
}

/// The keys of a row that carry text of the item the row names, and the field
/// each one is read from (FT-1771). Titles are handled apart.
const ROW_TEXT: &[(&str, &str)] = &[
    ("body", "body"),
    ("check", "acceptance"),
    ("choices", "choices"),
    ("objective", "objective"),
    ("owes", "owes"),
    ("recommendation", "recommendation"),
    ("summary", "summary"),
    ("text", "text"),
];

fn status_of(it: &ItemState) -> Value {
    match it.fields.get("status") {
        Some(s) => s.clone(),
        None => json!(if it.closed.is_some() {
            "closed"
        } else {
            "open"
        }),
    }
}

/// Every item id string found in `v` (depth first), at most the read-log cap.
/// Rules, the model and the card are skipped.
pub(crate) fn ids_in<S: disc::Store>(
    core: &Core<S>,
    v: &Value,
    out: &mut BTreeSet<u64>,
    depth_key: &str,
) where
    S::Error: std::fmt::Debug,
{
    if out.len() >= READ_LOG_CAP || matches!(depth_key, "rules" | "card" | "model") {
        return;
    }
    match v {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("id")
                && !s.starts_with('@')
                && let Ok(id) = parse_id(&**core.store.schema(), s)
            {
                out.insert(id);
            }
            for (k, x) in m {
                ids_in(core, x, out, k);
            }
        }
        Value::Array(a) => {
            for x in a {
                ids_in(core, x, out, depth_key);
            }
        }
        _ => {}
    }
}

/// Everything the read model contributes, computed under one read.
struct Gathered {
    /// `None` on an empty ledger: seq 0 is a real record, so 0 cannot stand
    /// for "nothing yet" (FT-393)
    marker: Option<u64>,
    /// the marker as text; `m:none` on an empty ledger (FT-387)
    marker_text: String,
    now: i64,
    now_local: String,
    today: String,
    rules: Vec<RuleRow>,
    /// Live rules of scopes this principal is not served, counted by scope
    /// (FT-881), so the brief can say the rules were filtered.
    rules_other: BTreeMap<String, usize>,
    computed: retract::Computed,
    /// Procedure loads told of a change by these retractions: (digest
    /// loaded, digest current now).
    proc_told: Vec<(String, Option<String>)>,
    /// The newest status updates; `None` when there are none.
    status: Option<Value>,
    you: Vec<Value>,
    others: Vec<Value>,
    needs: Vec<(String, Value)>,
    projects: Vec<Value>,
    projects_total: usize,
    focus: Option<(Value, Vec<Value>, Option<String>)>,
    decisions: Vec<Value>,
    changes: Value,
    /// FT-800: changes per item id since the basis, most first (top 10)
    digest: Vec<Value>,
    /// FT-1479: the marker that reads every change of this brief again, for
    /// when the budget cuts rows of it
    changes_from: String,
    next: Vec<Value>,
    counts: Value,
    working_on: Option<Value>,
    in_progress: Vec<Value>,
    blocked: Vec<Value>,
    blocked_total: usize,
    dangling: Vec<Value>,
    dangling_total: usize,
    tail: Vec<(String, Value)>,
    drift: Option<Value>,
    checkpoint: Option<String>,
    model: String,
    versions: BTreeMap<u64, u32>,
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Plain words for the service's tasks or memory near their limits, from
    /// the last published system reading (never collected by `brief`). Only
    /// inside flynnosd: another server's own cgroup is not FlynnOS's.
    pub(crate) fn limit_lines(&self) -> Vec<String> {
        if !self.system_shared {
            return Vec::new();
        }
        recognizer::limits::warnings(&self.system.snapshot())
    }

    /// Use this owner configuration for `brief` (goal, budget, rules, key).
    pub fn with_brief_cfg(mut self, cfg: BriefCfg) -> Self {
        self.brief_cfg = cfg;
        self
    }

    /// The `brief` tool. `handle` is the `session` argument the dispatcher
    /// took off the call.
    /// `rows` without the items told to stop or wait ([`parked`]).
    fn unparked(&self, rows: &[Value]) -> Vec<Value> {
        let schema = self.store.schema();
        self.store.read(|v, _| {
            rows.iter()
                .filter(|r| {
                    let id = r["id"].as_str();
                    !id.and_then(|s| parse_id(&**schema, s).ok())
                        .is_some_and(|id| parked(v, id))
                })
                .cloned()
                .collect()
        })
    }

    pub(crate) fn brief(&self, args: &Value, who: &Ident, handle: Option<&str>) -> CallToolResult {
        if let Some(r) = crate::wake_pack::try_pack(self, args, who, handle) {
            return r;
        }
        // FT-1650: `mode` is checked against the schema ("session" only)
        if args.get("mode").is_some() {
            return self.session_brief(args, who, handle);
        }
        let since = match self.since_of(args) {
            Ok(s) => s,
            Err(r) => return *r,
        };
        let model = match claimed_model_arg(args) {
            Ok(m) => m,
            Err(r) => return *r,
        };
        let rec = args.get("reconcile");
        let req = Req {
            since,
            handle: handle.map(str::to_owned),
            focus: args
                .get("focus")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            model,
            budget: args
                .get("budget")
                .and_then(Value::as_u64)
                .map(|b| (b as usize).clamp(BUDGET_MIN, BUDGET_MAX)),
            budget_given: args.get("budget").and_then(Value::as_u64).is_some(),
            rules_v: args
                .get("rules_v")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned()),
            reconcile: rec.is_some(),
            ack: strings(rec.and_then(|r| r.get("ack"))),
            check: strings(rec.and_then(|r| r.get("check"))),
            wake: rec
                .and_then(|r| r.get("wake"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            // `limit` is accepted but not advertised (PORTAL sends it)
            limit: args
                .get("limit")
                .and_then(Value::as_u64)
                .map_or(10, |l| (l as usize).clamp(1, 50)),
            by_gate: false,
        };
        let (value, text) = self.build_brief(who, &req);
        let mut r = CallToolResult::structured(value);
        r.content = vec![ContentBlock::text(text)];
        r
    }

    /// `brief`'s `since`, checked: a marker or time, not ahead of the head.
    pub(crate) fn since_of(&self, args: &Value) -> Result<Option<u64>, Box<CallToolResult>> {
        let since = match args.get("since").and_then(Value::as_str) {
            None => None,
            Some(s) => match self.since_arg(s) {
                Some(n) => Some(n),
                None => {
                    return Err(Box::new(error(
                        "invalid_argument",
                        format!("{s:?} is not a marker or a time"),
                        json!({}),
                        &[ArgError {
                            argument: "/since".into(),
                            code: "invalid_argument",
                            message: crate::reads::SINCE_SHAPES.into(),
                        }],
                    )));
                }
            },
        };
        // a marker past the head is a typo or from another store: "nothing
        // changed" would hide every change (FT-568)
        if let Some(n) = since {
            let head = self.store.read(|v, _| head_marker(v));
            let ahead = if head == BEFORE_FIRST {
                n > 0
            } else {
                n > head
            };
            if n != BEFORE_FIRST && ahead {
                let head_text = marker_text(head);
                return Err(Box::new(error(
                    "invalid_argument",
                    format!(
                        "marker {} is ahead of the head {head_text}; use a marker a brief returned",
                        marker_text(n)
                    ),
                    json!({"head": head_text}),
                    &[ArgError {
                        argument: "/since".into(),
                        code: "invalid_argument",
                        message: "use a marker a brief returned".into(),
                    }],
                )));
            }
        }
        Ok(since)
    }

    /// `brief {"mode":"session"}` (FT-1650): a session handle and the safety
    /// rules, for a helper that needs no more.
    ///
    /// It is not an orient. It records no brief, shows no item and delivers no
    /// retraction: the session's cursor, `last_brief_ms` and read log stay as
    /// they were. So a session minted here is `stale_time` to the freshness
    /// gate until a full brief, a session that was stale stays stale, and the
    /// next full brief still reports everything this one did not show.
    fn session_brief(&self, args: &Value, who: &Ident, handle: Option<&str>) -> CallToolResult {
        // these would be dropped silently, and an ack must never seem done
        let unused: Vec<ArgError> = ["since", "reconcile", "budget", "rules_v"]
            .into_iter()
            .filter(|k| args.get(*k).is_some())
            .map(|k| ArgError {
                argument: format!("/{k}"),
                code: "invalid_argument",
                message: "send it to a brief without mode".into(),
            })
            .collect();
        if !unused.is_empty() {
            return error(
                "invalid_argument",
                "mode \"session\" takes only session, focus and model".to_owned(),
                json!({}),
                &unused,
            );
        }
        let model = match claimed_model_arg(args) {
            Ok(m) => m,
            Err(r) => return *r,
        };
        // a focused project's own safety rules apply too, so a focus that
        // names nothing is refused (before a session is minted)
        let asked = args
            .get("focus")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|a| !a.is_empty());
        let focus = self.store.read(|v, _| {
            asked
                .and_then(|a| self.focus_hit(v, a))
                .map(|it| id_str(self, v, it.id))
        });
        if let (Some(asked), None) = (asked, &focus) {
            return error(
                "invalid_argument",
                format!("focus {asked:?} names no item or project"),
                json!({}),
                &[ArgError {
                    argument: "/focus".into(),
                    code: "invalid_argument",
                    message: "send an item id or a project name, or leave focus out".into(),
                }],
            );
        }
        let agent = who.actor.as_ref().map(|a| a.agent.as_str());
        let sx = self.sextant.as_ref();
        let mut sid = None;
        let mut replaced = false;
        if let (Some(sx), Some(agent), Some(p)) = (sx, agent, self.principal_of(who))
            && p.mints_session()
        {
            sid = Some(match sx.resolve(agent, handle) {
                Resolved::Ok(s) => s.id,
                other => {
                    replaced = !matches!(other, Resolved::Missing);
                    let conn = who.actor.as_ref().map_or("", |a| a.session.as_str());
                    sx.mint_keyed(agent, who.door, conn, self.key_fp_for(who).as_deref())
                        .id
                }
            });
        }
        if let (Some(sx), Some(sid), Some(m)) = (sx, sid.as_deref(), model.as_deref()) {
            sx.set_model(sid, m);
        }
        let shown = match (sx, sid.as_deref()) {
            (Some(sx), Some(sid)) => sx.shown(sid),
            _ => BTreeMap::new(),
        };
        let open = match (sx, sid.as_deref()) {
            (Some(sx), Some(sid)) => sx.open_retractions(sid),
            _ => Vec::new(),
        };
        let (rules, computed, marker, now) = self.store.read(|v, now| {
            let mut computed = retract::Computed::default();
            if let Some(sid) = sid.as_deref() {
                computed = retract::compute(sid, &shown, v);
                self.procedure_retractions(sid, v, &mut computed);
            }
            let rules = self.rules_for(v, agent, focus.as_deref());
            (rules, computed, head_marker(v), now)
        });
        // acks owed: what is open, plus what a full brief would deliver, so
        // health says what a full brief's would. Nothing is delivered here.
        let mut owed = open;
        if let (Some(sx), Some(sid)) = (sx, sid.as_deref()) {
            let new = computed.retractions.into_iter();
            owed.extend(new.filter(|r| sx.retraction(sid, &r.id).is_none()));
        }
        owed.retain(|r| r.class.ack_required());
        let to_ack = owed.iter().map(|r| r.item).collect::<BTreeSet<_>>().len();
        let (safe, mut why) = self.safe_state(who, &owed, replaced);
        if replaced {
            why.insert("session_replaced");
        }

        let mut o = Ordered::new();
        o.push("v", json!(BRIEF_V));
        o.push("rules_v", json!(rules_v(&rules)));
        o.push("rules", rules_json(&safety_rules(&rules)));
        o.push("marker", json!(marker_text(marker)));
        o.push("session", json!(sid));
        o.push("now_local", json!(self.local(now)));
        let missing_line = self.rule_gaps().1;
        let limit_lines = self.limit_lines();
        if safe != Safe::Yes || missing_line.is_some() || !limit_lines.is_empty() {
            let mut why = json!(why);
            add_limit_lines(&mut why, &limit_lines);
            let mut health = json!({"safe": safe.as_str(), "why": why});
            if let Some(line) = missing_line {
                health["rules_missing"] = json!(line);
            }
            o.push("health", health);
        }
        if to_ack > 0 {
            o.push("retractions_to_ack", json!(to_ack));
        }
        o.push("full", json!(SESSION_FULL));
        let mut r = CallToolResult::structured(Value::Object(o.to_map()));
        r.content = vec![ContentBlock::text(o.to_text())];
        r
    }

    /// The item a `focus` names: an id, or a title matched without case.
    pub(crate) fn focus_hit<'a>(&self, v: &'a View, asked: &str) -> Option<&'a ItemState> {
        // FT-1079: " ft-12 " names FT-12, as get reads it
        let asked = asked.trim();
        let schema = self.store.schema();
        parse_id(&**schema, asked)
            .or_else(|_| parse_id(&**schema, &asked.to_uppercase()))
            .ok()
            .and_then(|id| v.items.get(&id))
            .filter(|it| !it.voided)
            .or_else(|| {
                let lower = asked.to_lowercase();
                let named = |it: &&ItemState| {
                    title_of(it)
                        .as_str()
                        .is_some_and(|t| t.to_lowercase() == lower)
                };
                v.items
                    .values()
                    .filter(|i| {
                        !i.voided && (crate::overview::listed(&**schema, i) || i.kind == "project")
                    })
                    .filter(named)
                    .min_by_key(|i| (i.kind != "project", i.id))
            })
    }

    /// A brief for `who` without a tool call: the structured result and its
    /// ordered text. `session` is the handle the caller holds (a missing or
    /// bad one mints a new session for a principal that gets sessions);
    /// `budget` is in approximate tokens. Delivery side effects apply, so the
    /// refusal that embeds this counts as an orient.
    pub fn briefing(&self, who: &Ident, session: Option<&str>, budget: usize) -> (Value, String) {
        let req = Req {
            since: None,
            handle: session.map(str::to_owned),
            focus: None,
            model: None,
            budget: Some(budget.clamp(BUDGET_MIN, BUDGET_MAX)),
            budget_given: false,
            rules_v: None,
            reconcile: false,
            ack: Vec::new(),
            check: Vec::new(),
            wake: None,
            limit: 10,
            by_gate: true,
        };
        // the plain brief on purpose, also for a session bound to a work
        // order: its wake pack comes from its own `brief` call
        self.build_brief(who, &req)
    }

    /// The `retractions` rows of a brief, for the reader `agent`.
    pub(crate) fn retraction_rows(&self, rows: &[Retraction], agent: Option<&str>) -> Vec<Value> {
        // each row's item, and whether its text is from an outside source:
        // the item's creator or the writer of the change
        let item_names: Vec<(String, bool)> = self.store.read(|v, _| {
            rows.iter()
                .map(|r| {
                    let outside = v.items.get(&r.item).is_some_and(|it| {
                        self.item_prov(v, it) == "outside"
                            || it
                                .history
                                .iter()
                                .any(|h| h.seq == r.seq && self.entry_prov(v, h) == "outside")
                    });
                    (id_str(self, v, r.item), outside)
                })
                .collect()
        });
        rows.iter()
            .zip(&item_names)
            .map(|(r, (name, outside))| {
                let mut row = json!({
                    "id": r.id, "class": r.class.as_str(), "item": name,
                    "seen_v": vtok(r.seen_v), "seen_at": format!("m:{}", r.seen_m),
                    "now_v": vtok(r.now_v), "changed": changed_labels(&r.changed),
                    "was": r.was, "is": r.is, "by": r.by, "seq": r.seq,
                    "ack": r.class.ack_required(),
                    "state": if r.class.ack_required() { r.state.as_str() } else { "shown_once" }
                });
                if *outside {
                    row["prov"] = json!("outside");
                }
                // FT-558: this chat's own writes never retract, but a helper it
                // started (same agent, other session) still does: say so
                if agent == Some(r.by.as_str()) {
                    row["by_helper"] = json!(true);
                    row["by_note"] = json!("by your helper: the same agent in another session");
                }
                row
            })
            .collect()
    }

    /// The `reconcile` answer of a brief: `acked` and `ack_unknown` are what
    /// acknowledging `ack` gave, `check` the beliefs to compare.
    pub(crate) fn reconcile_block(
        &self,
        ack: &[String],
        check: &[String],
        wake_state: Option<&str>,
        acked: &[String],
        ack_unknown: &[String],
    ) -> Value {
        let rows = self.store.read(|v, _| retract::check(v, check));
        let mut stale = Vec::new();
        let mut current = Vec::new();
        // a malformed ack id is listed under ack_invalid, not unknown
        let mut unknown: Vec<String> = ack_unknown
            .iter()
            .filter(|a| ack_shaped(a))
            .cloned()
            .collect();
        let mut invalid = Vec::new();
        let mut ahead = Vec::new();
        for r in rows {
            match r.state {
                CheckState::Ahead { now_v } => {
                    ahead.push(format!("{} (now v:{now_v})", r.reference));
                }
                CheckState::Current => current.push(r.reference.clone()),
                CheckState::Stale { .. } => stale.push(format!(
                    "{}{}",
                    r.reference,
                    r.newer_than().unwrap_or_default()
                )),
                CheckState::Unknown => unknown.push(r.reference.clone()),
                CheckState::Invalid => invalid.push(r.reference.clone()),
            }
        }
        let mut out = json!({"acked": acked, "unknown": unknown, "stale": stale,
               "current": current, "wake": wake_state});
        if !invalid.is_empty() {
            out["invalid"] = json!(invalid);
            out["invalid_expected"] = json!("check items look like \"FT-12@v:3\"");
        }
        // FT-1079: a version the item never reached is not current
        if !ahead.is_empty() {
            out["ahead"] = json!(ahead);
            out["ahead_note"] = json!("these items have not reached that version; get them again");
        }
        let bad_ack: Vec<&String> = ack.iter().filter(|a| !ack_shaped(a)).collect();
        if !bad_ack.is_empty() {
            out["ack_invalid"] = json!(bad_ack);
            out["ack_expected"] =
                json!("ack ids are retraction ids from retractions[].id, like \"r:1254:FT-12\"");
        }
        if matches!(wake_state, Some("invalid" | "unknown")) {
            out["wake_expected"] = json!(format!("the current wake version is {WAKE_VERSION:?}"));
        }
        out
    }

    /// `health.why`: the codes in their fixed order, then the limit lines.
    pub(crate) fn health_why(&self, why: &BTreeSet<&'static str>) -> Value {
        let order = [
            "ack_safety",
            "ack_behavioural",
            "card_unsigned",
            "unknown_principal",
            "wake_outdated",
            "store_degraded",
            "session_replaced",
            "rule_altered",
            "no_safety_rules",
            "rule_waiting",
        ];
        let mut why_list = json!(
            order
                .iter()
                .copied()
                .filter(|w| why.contains(w))
                .collect::<Vec<_>>()
        );
        add_limit_lines(&mut why_list, &self.limit_lines());
        why_list
    }

    fn build_brief(&self, who: &Ident, req: &Req) -> (Value, String) {
        let cfg = &self.brief_cfg;
        let agent: Option<String> = who.actor.as_ref().map(|a| a.agent.clone());
        let principal = self.principal_of(who);
        let human = principal.as_ref().is_some_and(|p| p.human);
        let sx = self.sextant.as_ref();

        // ---- session: resolve, or mint for a principal that gets sessions
        let mut why: BTreeSet<&'static str> = BTreeSet::new();
        let mut sid: Option<String> = None;
        let mut prior_cursor: Option<u64> = None;
        let mut prior_brief_ms: Option<i64> = None;
        let cause = if req.by_gate {
            flynnos_sextant::Cause::Gate
        } else {
            flynnos_sextant::Cause::Brief
        };
        if let (Some(sx), Some(agent), Some(p)) = (sx, agent.as_deref(), principal.as_ref())
            && p.mints_session()
        {
            match sx.resolve(agent, req.handle.as_deref()) {
                Resolved::Ok(s) => {
                    // a brief on an empty ledger leaves no cursor but does
                    // set last_brief_ms: its basis is "from the start"
                    prior_cursor = s.cursor.or_else(|| s.last_brief_ms.map(|_| BEFORE_FIRST));
                    prior_brief_ms = s.last_brief_ms;
                    sid = Some(s.id);
                }
                other => {
                    if !matches!(other, Resolved::Missing) {
                        why.insert("session_replaced");
                    }
                    let conn = who.actor.as_ref().map_or("", |a| a.session.as_str());
                    sid = Some(
                        sx.mint_caused(
                            agent,
                            who.door,
                            conn,
                            self.key_fp_for(who).as_deref(),
                            cause,
                        )
                        .id,
                    );
                }
            }
        }
        let is_new = sid.is_some() && prior_cursor.is_none() && prior_brief_ms.is_none();
        // FT-1486: a session the sextant dropped leaves no sent-marks behind
        if let Some(sx) = sx {
            for sent in [&cfg.model_sent, &cfg.rules_sent] {
                sent.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|s, _| sx.session(s).is_some());
            }
        }

        // ---- delta basis: explicit since, session cursor, principal, none
        let mut basis_name = "none";
        let mut basis: Option<u64> = None;
        let mut basis_age_ms: Option<i64> = None;
        if let Some(s) = req.since {
            basis = Some(s);
            basis_name = "since";
        } else if let Some(c) = prior_cursor {
            basis = Some(c);
            basis_name = "session";
        } else if let (Some(sx), Some(agent), Some(_)) = (sx, agent.as_deref(), sid.as_ref())
            && let Some(c) = sx.latest_cursor(agent)
        {
            {
                basis = Some(c);
                basis_name = "principal";
                basis_age_ms = sx
                    .registry()
                    .into_iter()
                    .filter(|(s, _)| s.agent == agent && s.cursor == Some(c))
                    .filter_map(|(s, _)| s.last_brief_ms)
                    .max();
            }
        }

        // ---- ack first, so an acknowledged retraction is not listed again
        let mut acked: Vec<String> = Vec::new();
        let mut ack_unknown: Vec<String> = Vec::new();
        if let (Some(sx), Some(sid)) = (sx, sid.as_deref()) {
            for (id, r) in retract::ack(sx, sid, &req.ack) {
                match r {
                    AckResult::Acked | AckResult::Already => acked.push(id),
                    AckResult::Unknown => ack_unknown.push(id),
                }
            }
        } else {
            ack_unknown = req.ack.clone();
        }
        let shown = match (sx, sid.as_deref()) {
            (Some(sx), Some(sid)) => sx.shown(sid),
            _ => BTreeMap::new(),
        };
        let live: Vec<flynnos_sextant::Session> = sx.map(|s| s.live_sessions()).unwrap_or_default();

        // ---- everything the read model gives, under one read
        let limit = req.limit;
        let marks = crate::waiting::Marks::read(&self.tron);
        let mut g = self.store.read(|v, now| {
            self.gather(
                &marks,
                v,
                now,
                req,
                limit,
                basis,
                agent.as_deref(),
                sid.as_deref(),
                &live,
                &shown,
            )
        });
        // a session whose last brief was on an empty ledger reads "from the
        // start", shown as before: m:0 (the count still includes seq 0)
        if basis_name == "session" && basis == Some(BEFORE_FIRST) {
            g.changes["since"] = json!("m:0");
            if let Some(d) = g.drift.as_mut() {
                d["since"] = json!("m:0");
            }
        }

        // ---- deliver: retractions, then list what is open
        let mut open: Vec<Retraction> = Vec::new();
        if let (Some(sx), Some(sid)) = (sx, sid.as_deref()) {
            retract::deliver(sx, sid, &g.computed, g.marker.unwrap_or(0));
            for (loaded, now) in &g.proc_told {
                self.procedure_loads
                    .told(sid, loaded, now.as_deref(), g.now);
            }
            open = sx.open_retractions(sid);
        }
        let ack_open: Vec<Retraction> = open
            .iter()
            .filter(|r| r.class.ack_required())
            .cloned()
            .collect();
        let rows: Vec<Retraction> = open.iter().take(RETRACTION_ROWS).cloned().collect();
        let retraction_rows = self.retraction_rows(&rows, agent.as_deref());
        // informational rows are told once, then closed
        if let (Some(sx), Some(sid)) = (sx, sid.as_deref()) {
            for r in rows.iter().filter(|r| r.class == RClass::Informational) {
                sx.ack_retraction(sid, &r.id);
            }
        }

        // ---- wake and reconcile
        let wake_state: Option<&str> = req.wake.as_deref().map(wake_state_of);
        if wake_state == Some("outdated") {
            why.insert("wake_outdated");
        }
        let reconcile = req
            .reconcile
            .then(|| self.reconcile_block(&req.ack, &req.check, wake_state, &acked, &ack_unknown));

        // ---- health
        let transient = why.contains("wake_outdated") || why.contains("session_replaced");
        let (safe, durable) = self.safe_state(who, &ack_open, transient);
        why.extend(durable);
        let known = !why.contains("unknown_principal");
        let why_list = self.health_why(&why);

        // ---- focus
        let focus_id: Option<String> = g.focus.as_ref().and_then(|f| f.2.clone());

        // ---- the card (signed when a key is loaded)
        let card_safe = match safe {
            Safe::Yes => CardSafe::Yes,
            Safe::Partial => CardSafe::Partial,
            Safe::No => CardSafe::No,
        };
        let marker_text = g.marker_text.clone();
        let input = CardInput {
            t: g.now.max(0) as u64,
            marker: &marker_text,
            session: sid.as_deref(),
            actor: agent.as_deref(),
            goal: &cfg.goal,
            focus: focus_id.as_deref(),
            rules: &g.rules,
            checkpoint: g.checkpoint.as_deref(),
            safe: card_safe,
        };
        let card = match cfg.card_key.as_deref() {
            Some(k) => Card::build_signed(&input, k),
            None => Card::build_unsigned(&input),
        }
        .or_else(|_| Card::build_unsigned(&input));
        let card_signed = card.as_ref().is_ok_and(Card::is_signed);
        let card_value = card.map_or(Value::Null, |c| c.to_value());

        // ---- the model text: only when the caller needs it (FT-348)
        let model_v = format!("mv-{}", &sha256_hex(g.model.as_bytes())[..8]);
        let send_model = match (&sid, req.since) {
            (Some(sid), Some(_)) if !is_new => !cfg
                .model_sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(sid)
                .is_some_and(|h| *h == model_v),
            _ => true,
        };
        // FT-406: the model text is never cut by the list cutter, so a small
        // budget would be blown by it alone. Below its floor, send a pointer.
        let budget = req.budget.unwrap_or(cfg.budget_default.max(BUDGET_MIN));
        // FT-886: with a focus and a budget the caller set, the focus rows
        // come before the model text (which `get @kinds` gives anyway)
        let focus_tokens = match (&g.focus, req.budget_given) {
            (Some((_, items, _)), true) => tokens_of(&json!(items).to_string()),
            _ => 0,
        };
        let model_floor = tokens_of(&g.model) + MODEL_HEADROOM + focus_tokens;
        // FT-1047: with a budget the caller set, the work lists are filled
        // first; the model text comes back below only if it still fits
        let model_deferred = send_model && req.budget_given;
        let mut model_cut = send_model && (budget < model_floor || model_deferred);
        let send_model = send_model && !model_cut;
        if let (Some(sid), true) = (&sid, send_model) {
            cfg.model_sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(sid.clone(), model_v.clone());
        }

        // ---- assemble in the exact top-level order
        let mut o = Ordered::new();
        o.push("v", json!(BRIEF_V));
        o.push("home_zone", json!(self.cfg.time_zone.name()));
        o.push("model_v", json!(model_v));
        if send_model {
            o.push("model", json!(g.model));
        } else if model_cut {
            o.push("model", json!(MODEL_CUT));
        }
        // FT-442: the full rules go once per session while `rules_v` is
        // unchanged; a later brief (with `since`) lists only the safety-
        // strength rules, which are never dropped. FT-565: a caller that
        // names the current `rules_v` it holds gets the same, with or without
        // `since`; a changed `rules_v` always sends the full rules. The card
        // is unaffected.
        let rv = rules_v(&g.rules);
        let session_has = match (&sid, req.since) {
            (Some(sid), Some(_)) if !is_new => cfg
                .rules_sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(sid)
                .is_some_and(|h| *h == rv),
            _ => false,
        };
        // FT-1879: with a rule altered, nobody is told "unchanged"
        let (missing, missing_line, _) = self.rule_gaps();
        let rules_unchanged = !missing.contains(&"rule_altered")
            && (session_has || req.rules_v.as_deref() == Some(rv.as_str()));
        o.push("rules_v", json!(rv));
        if rules_unchanged {
            o.push("rules", rules_json(&safety_rules(&g.rules)));
            o.push(
                "rules_note",
                json!(format!("rules unchanged, rules_v {rv}; safety rules only")),
            );
        } else {
            o.push("rules", rules_json(&g.rules));
        }
        // FT-881: say when rules of other scopes were left out, and how to
        // read them
        if !g.rules_other.is_empty() {
            let shown = cfg.scopes_for(agent.as_deref());
            let first = g.rules_other.keys().next().cloned().unwrap_or_default();
            o.push(
                "rules_scopes",
                json!({"shown": shown, "other": g.rules_other,
                       "read": format!("find {{\"queries\":[{{\"kinds\":[\"rule\"],\"filter\":{{\"scope\":\"{first}\"}}}}]}}")}),
            );
        }
        o.push("goal", json!(cfg.goal));
        o.push("marker", json!(marker_text));
        o.push("session", json!(sid));
        let mut actor = json!({"agent": agent, "door": who.door.as_str(),
                   "role": if human { "human" } else { "agent" }, "known": known});
        // Stage 6: the key this SSH client signed in with, and whether it is
        // the one listed for this agent
        if who.door == crate::core::Door::Ssh
            && let Some((fp, check)) = &self.key
        {
            actor["key"] = json!({
                "fp": fp.as_deref().map(crate::keyid::short_fp),
                "check": check.as_str(),
                "mode": cfg.keys.mode.as_str(),
            });
        }
        o.push("actor", actor);
        o.push("door", self.door_block(who));
        o.push("now_local", json!(g.now_local));
        o.push("today", json!(g.today));
        let mut health = json!({"safe": safe.as_str(), "why": why_list,
            "gate_mode": cfg.gate.as_str(),
            "card": if card_signed { "signed" } else { "unsigned" }, "verified_to": null});
        if let Some(line) = missing_line {
            health["rules_missing"] = json!(line);
        }
        o.push("health", health);
        if let Some(mut d) = g.drift.clone() {
            d["basis"] = json!(basis_name);
            let age = prior_brief_ms
                .or(basis_age_ms)
                .map(|t| (g.now - t).max(0) / 1000);
            d["age_s"] = json!(age);
            o.push("drift", d);
        }
        o.push("retractions", json!(retraction_rows));
        o.push("retractions_total", json!(open.len()));
        // FT-1046: informational rows close as soon as they are shown, so say
        // that they will not come back and that only ack:true rows wait
        if rows.iter().any(|r| !r.class.ack_required()) {
            o.push(
                "retractions_note",
                json!("ack:false rows are shown once and are closed now; read them here. Only ack:true rows stay on every brief and count in the footer until you pass their ids in reconcile.ack."),
            );
        } else if open.len() > rows.len() {
            // FT-1661: all of these wait for an ack and hide the ones behind
            // them; acking is the reader's own act
            o.push(
                "retractions_note",
                json!(format!(
                    "{} more retractions wait behind these {}. Acknowledge the ones you have read with reconcile.ack (name their ids), then call brief again to get the rest.",
                    open.len() - rows.len(),
                    rows.len()
                )),
            );
        }
        if let Some(r) = reconcile {
            o.push("reconcile", r);
        }
        if let Some(s) = &g.status {
            o.push("status_updates", s.clone());
        }
        if let Some(d) = self
            .store
            .read_chain(|v, l| self.device_lines(v, l, who, sid.as_deref()))
        {
            o.push("devices", d);
        }
        if let Some(w) = &g.working_on {
            o.push("working_on", w.clone());
        }
        o.push("you", json!(g.you));
        o.push("others", json!(g.others));
        // FT-1074: a lease of this session that lapsed and was claimed again
        // is said here, so its holder knows work may be overwritten
        if let (Some(a), Some(s)) = (agent.as_deref(), sid.as_deref()) {
            let lost = self.store.read(|v, now| {
                let mut rows = Vec::new();
                for c in v.claims.values().filter(|c| {
                    c.holder.agent == a && c.holder.session == s && !c.released
                }) {
                    for (item, held_gen) in &c.items {
                        if v.item_gen.get(item) == Some(held_gen) {
                            continue;
                        }
                        let Some(now_c) = v.item_claim.get(item).and_then(|n| v.claims.get(n))
                        else {
                            continue;
                        };
                        // the same agent and session taking its own item again
                        // (a claim joined, FT-1062) is not a lost lease
                        if now_c.no == c.no
                            || (now_c.holder.agent == a && now_c.holder.session == s)
                        {
                            continue;
                        }
                        let mut r = json!({"item": id_str(self, v, *item), "your_claim": format!("cl-{}", c.no),
                            "taken_by": now_c.holder.agent, "session": now_c.holder.session,
                            "claim": format!("cl-{}", now_c.no)});
                        if now_c.live(now) {
                            r["until"] = json!(self.local(now_c.expires_ms));
                        }
                        rows.push(r);
                    }
                }
                rows
            });
            if !lost.is_empty() {
                o.push(
                    "lost_leases",
                    json!({"items": lost, "note": "your claim on these lapsed and another claim took them: read the item (get view work) before writing, and comment to the holder"}),
                );
            }
        }
        for (k, x) in &g.needs {
            o.push(k.clone(), x.clone());
        }
        // GitHub as PERISCOPE saw it, since this session's last brief (all
        // it kept for a fresh session); off unless configured
        if let Some(gh) = cfg
            .periscope_state
            .as_deref()
            .and_then(|p| github_block(p, prior_brief_ms.unwrap_or(0), g.now))
        {
            o.push("github", gh);
        }
        // Bosun (FT-1123): live on ARCADE, check due
        let check_live = cfg.periscope_state.as_deref().and_then(|p| {
            self.store
                .read(|v, _| check_live_block(v, &**self.store.schema(), p))
        });
        if let Some(cl) = &check_live {
            o.push("check_live", cl.clone());
        }
        // Bosun (FT-1132): the one thing to do next, with the steps
        // FT-1668: work told to stop or wait is not proposed again
        let stalled = g.needs.iter().find(|(k, _)| k == "stalled");
        let stalled = stalled.and_then(|(_, x)| x.as_array());
        let stalled = json!(self.unparked(stalled.map_or(&[][..], Vec::as_slice)));
        let mut next = self.unparked(&g.next);
        // never fall from parked ready work to work that is not ready
        let ready = |rows: &[Value]| rows.iter().any(|r| r["ready"] != false);
        let all_parked = ready(&g.next) && !ready(&next);
        if all_parked {
            next.clear();
        }
        let action = next_action(&g.you, Some(&stalled), check_live.as_ref(), &next);
        if let Some(n) = action.or_else(|| all_parked.then(nothing_ready)) {
            o.push("next_action", n);
        }
        // Kora (FT-793): open incidents, quiet devices, today's would-haves
        if let Some(k) = &cfg.kora {
            o.push("kora", k(g.now));
        }
        // FT-1126 (Bosun): the tickets Kora would have opened, for the PM to
        // triage; read defensively, left out when there are none
        if let Some(sec) = cfg
            .kora_read
            .as_ref()
            .and_then(|r| r("open-ticket-would-haves", g.now))
            .and_then(|v| kora_would_tickets(&v))
        {
            o.push("kora_would_tickets", sec);
        }
        o.push("projects", json!(g.projects));
        o.push("projects_total", json!(g.projects_total));
        if let Some((row, items, _)) = &g.focus {
            o.push("focus", row.clone());
            o.push("focus_items", json!(items));
        }
        o.push("decisions_since", json!(g.decisions));
        o.push("changes", g.changes.clone());
        o.push("next", json!(g.next));
        o.push("counts", g.counts.clone());
        o.push("in_progress", json!(g.in_progress));
        o.push("blocked", json!(g.blocked));
        o.push("blocked_total", json!(g.blocked_total));
        o.push("dangling", json!(g.dangling));
        o.push("dangling_total", json!(g.dangling_total));
        let tail_keys: Vec<String> = g.tail.iter().map(|(k, _)| k.clone()).collect();
        for (k, x) in &g.tail {
            o.push(k.clone(), x.clone());
        }
        o.push("card", card_value);
        o.push("cut", json!([]));

        // FT-1484: every row that names an outside item says so, before the
        // budget is measured. Rules and the card are confirmed records, and
        // `changes` rows carry their writer's label already.
        let keys: Vec<String> = o
            .keys()
            .filter(|k| !matches!(*k, "rules" | "card" | "changes" | "retractions"))
            .map(str::to_owned)
            .collect();
        self.store.read(|v, _| {
            for k in keys {
                if let Some(mut x) = o.get(&k).cloned() {
                    self.mark_outside(v, &mut x);
                    o.push(k, x);
                }
            }
        });

        // ---- the budget cutter
        // FT-567: a budget the caller set caps the rules too. The lists go
        // first; only if the answer still does not fit are the rules cut to
        // the safety ones, which are never dropped, and the note says how to
        // get them all. Rules that were cut are not recorded as sent.
        let count_rules = req.budget_given;
        // FT-1047: the whole answer, every list in full, before anything is cut
        let full_need = tokens_of(&o.to_text());
        let mut cut = cut_to_budget(&mut o, budget, &tail_keys, count_rules);
        // FT-800: when rows of changes were cut, a digest (changes per item,
        // top 10) says where they went
        // FT-1479: the session's cursor moves past the cut rows, so the answer
        // says there are more and from where (the call is in `cut_read`)
        if cut.iter().any(|c| c == "changes.recent")
            && let Some(mut ch) = o.get("changes").cloned()
        {
            if !g.digest.is_empty() {
                ch["digest"] = json!(g.digest);
            }
            ch["more"] = json!(true);
            ch["next_since"] = json!(g.changes_from);
            // `cut_read` carries this same call: once is enough on a budget
            if let Some(m) = ch.as_object_mut() {
                m.remove("more_call");
            }
            o.push("changes", ch);
        }
        // the budget that brings the model back varies with the lists, so it
        // goes in `cut_read`, after everything stable (FT-1486)
        let mut model_need = None;
        let mut rules_cut = false;
        if count_rules && !rules_unchanged && tokens_of(&o.to_text()) > budget {
            let safety_rows = safety_rules(&g.rules);
            if g.rules.len() > safety_rows.len() {
                // FT-800: no rule disappears: the others stay as id plus
                // their first words
                let others: Vec<RuleRow> = g
                    .rules
                    .iter()
                    .filter(|r| r.strength() != RuleStrength::Safety)
                    .cloned()
                    .collect();
                o.push("rules", rules_json(&safety_rows));
                insert_after(&mut o, "rules", "rules_short", short_rules(&others));
                insert_after(
                    &mut o,
                    "rules_short",
                    "rules_note",
                    json!(format!(
                        "rules cut to fit budget {budget}: safety rules in full, the rest as id and first words in rules_short; budget {BUDGET_MAX} and no rules_v brings all of them in full"
                    )),
                );
                cut.insert(0, "rules".to_owned());
                rules_cut = true;
                // FT-887: a budget so small that even the first words do not
                // fit gets the ids alone (no rule disappears, FT-800); one
                // rule is read with get @rule/<id>
                if budget <= SMALL_BUDGET || tokens_of(&o.to_text()) > budget {
                    let mut sorted = others.clone();
                    flynnos_sextant::rules::sort_rules(&mut sorted);
                    let ids: Vec<Value> = sorted.iter().map(|r| json!(r.id())).collect();
                    o.push("rules_short", Value::Array(ids));
                    insert_after(
                        &mut o,
                        "rules_short",
                        "rules_note",
                        json!(format!(
                            "rules cut to fit budget {budget}: safety in full, ids only in rules_short (get @rule/<id>); budget {BUDGET_MAX}, no rules_v, brings all"
                        )),
                    );
                }
            }
        }
        if model_deferred {
            // FT-1047: the pointer is in; the model replaces it only when
            // nothing else was cut and the whole answer still fits
            let pointer = tokens_of(&o.get("model").map(Value::to_string).unwrap_or_default());
            let model_tokens = tokens_of(&json!(g.model).to_string());
            let now = tokens_of(&o.to_text());
            if cut.is_empty() && now.saturating_sub(pointer) + model_tokens <= budget {
                o.push("model", json!(g.model));
                model_cut = false;
                if let Some(sid) = &sid {
                    cfg.model_sent
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(sid.clone(), model_v.clone());
                }
            } else {
                // a budget that really brings it: the answer with every list
                // and every rule in full, as measured before any cut, plus
                // the model and the cut keys
                model_need = Some(full_need.saturating_sub(pointer) + model_tokens + 20);
            }
        }
        if model_cut {
            cut.insert(0, "model".to_owned());
        }
        // FT-887: a budget so small that the never-cut parts alone do not fit
        // gets them slimmed: the card without its rules_top (it is signed
        // again over what it carries), the long reference sentences, the
        // empty lists
        let mut real_ledger = false;
        if count_rules && tokens_of(&o.to_text()) > budget {
            let slim = match cfg.card_key.as_deref() {
                Some(k) => Card::build_signed_top(&input, k, 0),
                None => Card::build_unsigned_top(&input, 0),
            }
            .or_else(|_| Card::build_unsigned_top(&input, 0));
            if let Ok(c) = slim {
                o.push("card", c.to_value());
                cut.push("card.rules_top".to_owned());
            }
            // the cut list and the calls that read each cut part come after
            // this and cost tokens too: keep room for them
            floor_trim(
                &mut o,
                budget.saturating_sub(CUT_NOTES_RESERVE),
                &mut cut,
                &mut real_ledger,
            );
        }
        // FT-887: at a floor budget the cut list names each part once
        // (`github`, not its three lists) and one read covers them all
        let floor = real_ledger;
        let changes_cut = g.changes["total"].as_u64() != Some(0)
            && cut.iter().any(|k| k == "changes.recent" || k == "changes");
        if floor {
            final_trims(&mut o, &mut cut);
            let mut seen = BTreeSet::new();
            cut = cut
                .iter()
                .map(|k| k.split(['.', ' ']).next().unwrap_or(k).to_owned())
                .filter(|k| seen.insert(k.clone()))
                .collect();
        }
        o.push("cut", json!(cut));
        // FT-1048: each cut part that has a read of its own says which call
        let mut reads: serde_json::Map<String, Value> = cut
            .iter()
            .filter_map(|k| cut_read(k).map(|c| (k.clone(), c)))
            .collect();
        if changes_cut {
            reads.insert("changes.recent".into(), changes_read(&g.changes_from));
        }
        // FT-887: the sections turned into counts share one read
        if cut.iter().any(|k| COMPACTED.contains(&k.as_str())) {
            // the one read covers these
            reads.remove("working_on.items");
            reads.insert(
                "sections".into(),
                json!({"tool": "brief", "arguments": {"budget": BUDGET_MAX}}),
            );
        }
        if let Some(need) = model_need
            && cut.iter().any(|k| k == "model")
        {
            reads.insert(
                "model".into(),
                json!({"tool": "brief", "arguments": {"budget": need.min(BUDGET_MAX)}}),
            );
        }
        // FT-887: at a floor budget the rules note already names its read, so
        // the second copy goes
        if count_rules
            && tokens_of(&o.to_text()) + tokens_of(&Value::Object(reads.clone()).to_string())
                > budget
        {
            reads.remove("rules");
        }
        // FT-887: over the budget with the parts that are never cut: one
        // generic read, not a call per part
        if floor && !reads.is_empty() {
            let mut all = json!({"tool": "brief", "arguments": {"budget": BUDGET_MAX}});
            // FT-1479: without it that read starts after the cut changes
            if changes_cut {
                all["arguments"]["since"] = json!(g.changes_from);
            }
            reads = serde_json::Map::new();
            reads.insert("all".into(), all);
        }
        // FT-1661: more retractions than one brief lists: the shown-once rows
        // are closed now, so the next brief brings the next ones. When every
        // row waits for an ack there is no call, only the note above: a
        // ready-made call never acknowledges anything.
        if open.len() > rows.len()
            && rows.iter().any(|r| !r.class.ack_required())
            && let Some(sid) = &sid
        {
            reads.insert(
                "retractions".into(),
                json!({"tool": "brief", "arguments": {"session": sid, "budget": BUDGET_MIN}}),
            );
        }
        if !reads.is_empty() {
            o.push("cut_read", Value::Object(reads));
        }
        if count_rules {
            let used = tokens_of(&o.to_text());
            if used > budget {
                // what is never cut (the header, the retractions, the safety
                // rules, the card) is bigger than the budget: say so instead
                // of hiding it
                o.push(
                    "over_budget",
                    json!({"tokens_est": used, "why": over_budget_why(&o, budget)}),
                );
            }
        }
        if let (Some(sid), false, false) = (&sid, rules_unchanged, rules_cut) {
            cfg.rules_sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(sid.clone(), rv.clone());
        }
        // rules that were cut are owed again: the generic read carries
        // `since` (FT-1479), which must not read as "rules unchanged"
        if let (Some(sid), true) = (&sid, rules_cut) {
            cfg.rules_sent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(sid);
        }

        // ---- delivery side effects
        if let (Some(sx), Some(sid)) = (sx, sid.as_deref()) {
            let mut found = BTreeSet::new();
            for k in o.keys().map(str::to_owned).collect::<Vec<_>>() {
                if let Some(x) = o.get(&k) {
                    ids_in(self, x, &mut found, &k);
                }
            }
            let items: Vec<(u64, u32)> = found
                .iter()
                .filter_map(|i| g.versions.get(i).map(|v| (*i, *v)))
                .collect();
            sx.record_shown(sid, &items, g.marker.unwrap_or(0));
            if let Some(m) = req.model.as_deref() {
                sx.set_model(sid, m);
            }
            // only a focus that resolved is recorded (FT-578)
            let focus_rec = g.focus.as_ref().and_then(|f| f.2.clone());
            sx.record_brief_caused(
                sid,
                g.marker,
                focus_rec.as_deref(),
                req.wake.as_deref(),
                cause,
            );
        }

        (Value::Object(o.to_map()), o.to_text())
    }

    /// FT-799: which door this is (local or remote), what it lacks that the
    /// server has, and how to reach the other door. The two doors keep
    /// separate sessions.
    fn door_block(&self, who: &Ident) -> Value {
        let remote = who.door == crate::core::Door::Remote;
        let mut lacks: Vec<String> = self
            .catalog
            .iter()
            .filter(|t| {
                !who.may_use(t) || self.door_allow.as_ref().is_some_and(|a| !a.lists(t.name))
            })
            .map(|t| t.name.to_owned())
            .collect();
        let paths = !remote && self.uploads.as_ref().is_some_and(|u| !u.roots.is_empty());
        if !paths {
            lacks.push(format!("{PATH_UPLOAD}: send base64"));
        }
        // the same words on both doors (FT-902)
        let other = if remote {
            format!(
                "local: the flynnos server Claude Code runs (stdio, over SSH); it has {PATH_UPLOAD}; its own session, so brief there first"
            )
        } else {
            "remote: the FlynnOS connector in the Claude apps; its own session, so brief there first".to_owned()
        };
        json!({"this": if remote { "remote" } else { "local" }, "lacks": lacks, "other": other})
    }

    /// The rules this principal is served: the confirmed, live rule records,
    /// cut to the principal's scopes (and the focus project's own), safety
    /// first (C-26). Both `brief` and the card use it.
    pub(crate) fn rules_for(
        &self,
        v: &View,
        agent: Option<&str>,
        focus: Option<&str>,
    ) -> Vec<RuleRow> {
        let cfg = &self.brief_cfg;
        scoped_rules(gather(&*cfg.rules, v), &cfg.scopes_for(agent), focus)
    }

    /// The live rules this principal is not served, counted by scope
    /// (FT-881): what [`Self::rules_for`] left out.
    pub(crate) fn rules_left_out(
        &self,
        v: &View,
        agent: Option<&str>,
        focus: Option<&str>,
    ) -> BTreeMap<String, usize> {
        let cfg = &self.brief_cfg;
        let scopes = cfg.scopes_for(agent);
        let mut out = BTreeMap::new();
        for r in gather(&*cfg.rules, v) {
            if !scopes.iter().any(|s| s == r.scope()) && focus != Some(r.scope()) {
                *out.entry(r.scope().to_owned()).or_insert(0) += 1;
            }
        }
        out
    }

    /// The `prov` label of an item: who created it, from the role TRON
    /// recorded for that write. An item with no history reads as `outside`.
    pub(crate) fn item_prov(&self, v: &View, it: &ItemState) -> &'static str {
        match it.history.first() {
            Some(h) => self.entry_prov(v, h),
            None => "outside",
        }
    }

    /// The `prov` label of one change of an item, by the role TRON recorded
    /// for it.
    pub(crate) fn entry_prov(&self, v: &View, h: &flynnos_items::model::HistEntry) -> &'static str {
        let role = v
            .journal
            .get(&h.meta.rc)
            .and_then(|j| j.blob.get("role"))
            .and_then(Value::as_str);
        self.brief_cfg.prov_of(role, &h.meta.agent)
    }

    /// Add `prov` to every row that names an item.
    fn tag_rows(&self, v: &View, rows: &mut [Value]) {
        let schema = self.store.schema().clone();
        for r in rows {
            let it = r
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| parse_id(&*schema, s).ok())
                .and_then(|id| v.items.get(&id));
            if let (Some(it), Some(o)) = (it, r.as_object_mut()) {
                o.insert("prov".into(), json!(self.item_prov(v, it)));
            }
        }
    }

    /// The item `id` names, if it names one.
    fn item_of<'a>(&self, v: &'a View, id: &str) -> Option<&'a ItemState> {
        parse_id(&**self.store.schema(), id)
            .ok()
            .and_then(|id| v.items.get(&id))
    }

    /// Whether `id` names an item an outside source created.
    fn outside_item(&self, v: &View, id: &str) -> bool {
        self.item_of(v, id)
            .is_some_and(|it| self.item_prov(v, it) == "outside")
    }

    /// Whether an outside source ever wrote the value `field` holds now
    /// (FT-1771). An owner or agent writing that value again does not clear
    /// it; writing other words does.
    fn outside_field(&self, v: &View, it: &ItemState, field: &str) -> bool {
        use flynnos_items::model::Event;
        let Some(now) = it.fields.get(field) else {
            return false;
        };
        it.history.iter().any(|h| {
            let wrote = match &h.ev {
                Event::Created { fields, .. } => fields.get(field),
                Event::Patched { set, .. } | Event::KindChanged { set, .. } => set.get(field),
                _ => None,
            };
            wrote == Some(now) && self.entry_prov(v, h) == "outside"
        })
    }

    /// Whether the title a row shows for `it` (the field `title_of` reads)
    /// is from an outside source.
    fn outside_title(&self, v: &View, it: &ItemState) -> bool {
        let field = ["title", "subject", "name"]
            .into_iter()
            .find(|f| it.fields.contains_key(*f))
            .or((it.kind == "step").then_some("text"));
        self.item_prov(v, it) == "outside" || field.is_some_and(|f| self.outside_field(v, it, f))
    }

    /// Add `prov: outside` to every row, at any depth, that names an item an
    /// outside source created (FT-1484) or shows text of it that an outside
    /// source wrote (FT-1771), and `about_prov: outside` to a row whose title
    /// is such a title of another item (`handed`). Only that value: it
    /// changes how the row's text is read, and the brief has a budget.
    pub(crate) fn mark_outside(&self, v: &View, x: &mut Value) {
        match x {
            Value::Array(a) => a.iter_mut().for_each(|x| self.mark_outside(v, x)),
            Value::Object(o) => {
                o.values_mut().for_each(|x| self.mark_outside(v, x));
                let named = |k: &str| {
                    o.get(k)
                        .and_then(Value::as_str)
                        .and_then(|id| self.item_of(v, id))
                };
                let about = named("about");
                let own = named("id").is_some_and(|it| {
                    self.item_prov(v, it) == "outside"
                        // a title beside `about` is that item's, not this one's
                        || (about.is_none()
                            && (o.contains_key("title") || o.contains_key("name"))
                            && self.outside_title(v, it))
                        || ROW_TEXT.iter().any(|(key, field)| {
                            o.contains_key(*key) && self.outside_field(v, it, field)
                        })
                });
                let about = about.is_some_and(|it| self.outside_title(v, it));
                if own {
                    o.insert("prov".into(), json!("outside"));
                }
                if about {
                    o.insert("about_prov".into(), json!("outside"));
                }
            }
            _ => {}
        }
    }

    fn creator(it: &ItemState) -> Option<&flynnos_items::model::Meta> {
        it.history.first().map(|h| &h.meta)
    }

    /// The newest checkpoint of the caller's own chain, for the signed card:
    /// the focus project's when it has one, else the newest of the chain
    /// (FT-970: a fresh session of the same agent starts with none; a
    /// principal without sessions is judged by its agent). FT-1023: the chain
    /// is the caller's own either way, so another agent's checkpoint on the
    /// focus project never reaches this card, and a caller with no agent name
    /// gets none.
    pub(crate) fn card_checkpoint(
        &self,
        v: &View,
        agent: Option<&str>,
        sid: Option<&str>,
        focus: Option<&str>,
    ) -> Option<String> {
        let agent = agent?;
        let newest = |keep: &dyn Fn(&ItemState) -> bool| {
            v.items
                .values()
                .filter(|i| i.kind == "checkpoint" && !i.voided && keep(i))
                .max_by_key(|i| i.history.first().map_or(0, |h| h.seq))
                .map(|i| id_str(self, v, i.id))
        };
        let own = |i: &ItemState| {
            Self::creator(i).is_some_and(|m| m.agent == agent && sid.is_none_or(|s| m.session == s))
        };
        focus
            .and_then(|f| {
                newest(&|i| own(i) && i.fields.get("project").and_then(Value::as_str) == Some(f))
            })
            .or_else(|| newest(&own))
    }

    /// The typed `you` rows from records: loops the principal owes or
    /// opened, its latest checkpoint and the focus project's, and the open
    /// handoffs addressed to it (or to `any`).
    fn record_you_rows(
        &self,
        v: &View,
        now: i64,
        agent: Option<&str>,
        focus: Option<&str>,
    ) -> Vec<Value> {
        let age = |it: &ItemState| Self::creator(it).map_or(0, |m| (now - m.t).max(0) / 1000);
        let created_seq = |it: &ItemState| it.history.first().map_or(0, |h| h.seq);
        let mut out = Vec::new();
        let Some(agent) = agent else {
            return out;
        };
        let text = |it: &ItemState, f: &str| it.fields.get(f).cloned().unwrap_or(Value::Null);
        fn field<'a>(it: &'a ItemState, f: &str) -> Option<&'a str> {
            it.fields.get(f).and_then(Value::as_str)
        }

        let mut loops: Vec<&ItemState> = v
            .items
            .values()
            .filter(|i| i.kind == "open_loop" && !i.voided)
            .filter(|i| field(i, "state").unwrap_or("open") == "open")
            .filter(|i| {
                field(i, "owes").is_some_and(|o| o.strip_prefix("agent:") == Some(agent))
                    || Self::creator(i).is_some_and(|m| m.agent == agent)
            })
            .collect();
        loops.sort_by_key(|i| std::cmp::Reverse(created_seq(i)));
        for it in loops.into_iter().take(LIST_ROWS) {
            out.push(
                json!({"type": "loop", "id": id_str(self, v, it.id), "text": text(it, "text"),
                "owes": text(it, "owes"), "age_s": age(it), "prov": self.item_prov(v, it)}),
            );
        }

        let mut cps: Vec<&ItemState> = Vec::new();
        let newest = |keep: &dyn Fn(&ItemState) -> bool| {
            v.items
                .values()
                .filter(|i| i.kind == "checkpoint" && !i.voided && keep(i))
                .max_by_key(|i| created_seq(i))
        };
        cps.extend(newest(&|i| {
            Self::creator(i).is_some_and(|m| m.agent == agent)
        }));
        // a hand-written one of the focus project wins over the daemon's own
        // mechanical ones, however new (FT-1677)
        if let Some(f) = focus
            && let Some(c) = v
                .items
                .values()
                .filter(|i| i.kind == "checkpoint" && !i.voided)
                .filter(|i| field(i, "project") == Some(f))
                .max_by_key(|i| (field(i, "by_kind") != Some("mechanical"), created_seq(i)))
            && !cps.iter().any(|x| x.id == c.id)
        {
            cps.push(c);
        }
        for it in cps {
            out.push(json!({"type": "checkpoint", "id": id_str(self, v, it.id),
                "summary": text(it, "summary"), "project": text(it, "project"), "age_s": age(it)}));
        }

        let expire_s = i64::try_from(self.brief_cfg.handoff_expire_h)
            .unwrap_or(i64::MAX / 4096)
            .saturating_mul(3600);
        let mut hos: Vec<&ItemState> = v
            .items
            .values()
            .filter(|i| i.kind == "handoff" && !i.voided)
            .filter(|i| field(i, "state").unwrap_or("open") == "open")
            .filter(|i| age(i) < expire_s)
            .filter(|i| matches!(field(i, "receiver"), Some(r) if r == agent || r == "any"))
            .collect();
        hos.sort_by_key(|i| std::cmp::Reverse(created_seq(i)));
        for it in hos.into_iter().take(5) {
            out.push(json!({"type": "handoff", "id": id_str(self, v, it.id),
                "objective": text(it, "objective"),
                "from": Self::creator(it).map_or("", |m| m.agent.as_str()), "age_s": age(it)}));
        }
        out
    }

    /// The newest status updates (FT-677): how long ago the newest was
    /// written, the marker of that write (`history` or `brief` with it as
    /// `since` gives what changed after it), and up to [`STATUS_ROWS`] rows
    /// with the newest body whole and the others clipped. Their text is what
    /// an agent or a person wrote, so every row carries its `prov`.
    fn status_rows(&self, v: &View, now: i64, basis: Option<u64>) -> Option<Value> {
        let live: Vec<&ItemState> = flynnos_records::status_updates(v, None).collect();
        let newest = live.first()?;
        let rows: Vec<Value> = live
            .iter()
            .take(STATUS_ROWS)
            .enumerate()
            .map(|(i, it)| {
                let text = |f: &str| it.fields.get(f).and_then(Value::as_str);
                let mut r = json!({"id": id_str(self, v, it.id), "title": title_of(it),
                    "by": it.created.agent, "prov": self.item_prov(v, it),
                    "at": self.local(it.created.t), "body": text("body").unwrap_or("")});
                if let Some(h) = text("health") {
                    r["health"] = json!(h);
                }
                if let Some(m) = flynnos_records::corrected(it) {
                    r["edited_by"] = json!(m.agent);
                }
                if i > 0 {
                    clip_body(&mut r, STATUS_CLIP);
                }
                r
            })
            .collect();
        let mut out = json!({
            "newest_age_s": (now - newest.created.t).max(0) / 1000,
            "newest_marker": marker_text(newest.history.first().map_or(0, |h| h.seq)),
            "total": live.len(),
            "recent": rows,
        });
        // how many were written since this caller last looked (FT-738)
        if let Some(b) = basis {
            let lo = first_unseen(b);
            out["new"] = json!(
                live.iter()
                    .filter(|it| it.history.first().is_some_and(|h| h.seq >= lo))
                    .count()
            );
        }
        Some(out)
    }

    /// The tickets being worked on (status `doing`), the last touched first
    /// (FT-738). `None` when there are none. Claims are another thing: a
    /// short lock, listed under `in_progress`.
    fn working_on(&self, v: &View) -> Option<Value> {
        let schema = self.store.schema();
        let mut l: Vec<&ItemState> = v
            .items
            .values()
            .filter(|it| crate::overview::is_open_listed(&**schema, it))
            .filter(|it| it.fields.get("status").and_then(Value::as_str) == Some("doing"))
            .collect();
        l.sort_by_key(|it| std::cmp::Reverse((it.updated.t, it.id)));
        (!l.is_empty()).then(|| {
            json!({"total": l.len(), "items": l.iter().take(WORKING_ROWS)
                .map(|it| json!({"id": id_str(self, v, it.id), "title": title_of(it)}))
                .collect::<Vec<_>>()})
        })
    }

    /// The read-model part of a brief (one read, no side effects).
    #[allow(clippy::too_many_arguments)]
    fn gather(
        &self,
        marks: &crate::waiting::Marks,
        v: &View,
        now: i64,
        req: &Req,
        limit: usize,
        basis: Option<u64>,
        agent: Option<&str>,
        sid: Option<&str>,
        live: &[flynnos_sextant::Session],
        shown: &BTreeMap<u64, flynnos_sextant::Shown>,
    ) -> Gathered {
        let schema = self.store.schema().clone();
        let listed = |it: &ItemState| crate::overview::listed(&*schema, it);
        let mut by_kind: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for it in v.items.values().filter(|i| listed(i)) {
            let e = by_kind.entry(it.kind.as_str()).or_default();
            if it.closed.is_some() {
                e.1 += 1
            } else {
                e.0 += 1
            }
        }
        let counts: Map<String, Value> = by_kind
            .into_iter()
            .map(|(k, (o, c))| (k.to_owned(), json!({"open": o, "closed": c})))
            .collect();

        // claims: everyone's (in_progress), mine (you), others' holds
        let item_row = |id: u64| {
            let it = &v.items[&id];
            json!({"id": id_str(self, v, it.id), "title": title_of(it)})
        };
        let mut in_progress = Vec::new();
        let mut you = Vec::new();
        for (c, items) in crate::overview::live_claims(v, now) {
            in_progress.push(
                json!({"claim": format!("cl-{}", c.no), "holder": c.holder.agent,
                "session": c.holder.session, "expires_in_s": (c.expires_ms - now).max(0) / 1000,
                "items": items.iter().map(|i| item_row(*i)).collect::<Vec<_>>()}),
            );
            // FT-1053: with a session, `you` is what this session holds;
            // the same agent's other chats show under others (mine:true)
            let yours = match sid {
                Some(s) => c.holder.session == s,
                None => agent == Some(c.holder.agent.as_str()),
            };
            if yours {
                you.push(json!({"type": "claim", "id": format!("cl-{}", c.no),
                    "items": items.iter().map(|i| id_str(self, v, *i)).collect::<Vec<_>>(),
                    "expires_in_s": (c.expires_ms - now).max(0) / 1000}));
            }
        }
        // FT-1129: what this session recently let go of, and how: the
        // disposition a release carries (done, waiting, blocked, yielded) and
        // its reason, newest first, so a resume sees where it left off
        let mut let_go: Vec<(u64, Value)> = v
            .claims
            .values()
            .filter(|c| {
                c.released
                    && match sid {
                        Some(s) => c.holder.session == s,
                        None => agent == Some(c.holder.agent.as_str()),
                    }
            })
            .filter_map(|c| {
                let end = c.ended.as_ref()?;
                if end.owner || now - end.meta.t > RELEASED_SHOWN_MS {
                    return None;
                }
                let reason = end.reason.as_deref().unwrap_or("");
                let (disposition, rest) = match reason
                    .strip_prefix('[')
                    .and_then(|r| r.split_once(']'))
                    .filter(|(d, _)| crate::writes::RELEASE_DISPOSITIONS.contains(d))
                {
                    Some((d, r)) => (Some(d), r.trim()),
                    None => (None, reason),
                };
                let mut row = json!({"type": "released", "id": format!("cl-{}", c.no),
                    "items": c.items.keys().map(|i| id_str(self, v, *i)).collect::<Vec<_>>()});
                if let Some(d) = disposition {
                    row["disposition"] = json!(d);
                }
                if !rest.is_empty() {
                    row["reason"] = json!(rest);
                }
                Some((end.seq, row))
            })
            .collect();
        let_go.sort_by_key(|(seq, _)| std::cmp::Reverse(*seq));
        you.extend(let_go.into_iter().take(RELEASED_SHOWN).map(|(_, r)| r));
        // peers: the other sessions heard from inside the window, most
        // recently heard first (ties by session number), capped. A row leaves
        // out an empty focus and no holds, to keep the line small.
        let window_ms = i64::from(self.brief_cfg.peers_window_min) * 60_000;
        let mut others: Vec<((i64, u64), Value)> = Vec::new();
        for s in live
            .iter()
            .filter(|s| Some(s.id.as_str()) != sid && now - s.last_call_ms < window_ms)
        {
            let holds: Vec<String> = v
                .claims
                .values()
                .filter(|c| c.live(now) && c.holder.session == s.id)
                .flat_map(|c| {
                    crate::overview::claim_items(v, c, now)
                        .into_iter()
                        .map(|i| id_str(self, v, i))
                })
                .collect();
            // a focus is a session's word at its last focused brief:
            // past FOCUS_STALE_MS it is dropped rather than shown as current
            let age = s.focus_ms.map(|t| (now - t).max(0));
            let fresh = age.is_some_and(|a| a < FOCUS_STALE_MS);
            let idle_ms = (now - s.last_call_ms).max(0);
            let mut row = json!({"session": s.id, "agent": s.agent,
                "door": s.door.as_str(), "idle_s": idle_ms / 1000});
            if Some(s.agent.as_str()) == agent {
                row["mine"] = json!(true);
            }
            if let (true, Some(f)) = (fresh, &s.focus) {
                row["focus"] = json!(f);
                row["focus_age_s"] = json!(age.map_or(0, |a| a / 1000));
            }
            if !holds.is_empty() {
                row["holds"] = json!(holds);
            }
            let n = flynnos_sextant::state::parse_handle(&s.id).unwrap_or(u64::MAX);
            others.push(((idle_ms, n), row));
        }
        others.sort_by_key(|(k, _)| *k);
        let others: Vec<Value> = others
            .into_iter()
            .map(|(_, j)| j)
            .take(PEERS_ROWS)
            .collect();

        let blocked: Vec<Value> = crate::overview::blocked(&*schema, v)
            .into_iter()
            .map(|(id, b)| {
                json!({"id": id_str(self, v, id), "title": title_of(&v.items[&id]),
                    "blocked_by": b.iter().map(|x| id_str(self, v, *x)).collect::<Vec<_>>()})
            })
            .collect();
        let dangling: Vec<Value> = v
            .dangling()
            .into_iter()
            .map(|d| {
                json!({"lk": format!("LK-{}", d.no), "type": d.ty,
                    "from": d.from.to_string(), "to": d.to.to_string(), "gone": d.end.to_string(),
                    "fix": {"op": "unlink", "link": format!("LK-{}", d.no)}})
            })
            .collect();

        // suggested next: open, unblocked, unclaimed, no open children
        let next: Vec<Value> = crate::overview::next_ready(&*schema, v, now)
            .into_iter()
            .take(limit)
            .map(|(id, u, ready)| {
                let it = &v.items[&id];
                let mut j = json!({"id": id_str(self, v, it.id), "v": vtok(it.version), "title": title_of(it)});
                if let Some(u) = u {
                    j["urgency"] = json!(u);
                }
                // FT-1049: ready rows come first; a row after them says it is not
                if !ready {
                    j["ready"] = json!(false);
                }
                j
            })
            .collect();

        let marker = v.last_seq;
        let head_text = marker_text(head_marker(v));
        // `m:none` means from the very start: no basis for the plugin sections
        let since = basis.filter(|s| *s != BEFORE_FIRST);
        let sections = crate::waiting::brief_sections(v, &*schema, now, limit, since, marks);
        // legacy: the last 40 events when there is no basis
        let lo = basis.map_or_else(|| marker.saturating_sub(39), first_unseen);
        let floor = lo.saturating_sub(1);
        let mine = |m: &flynnos_items::model::Meta| match sid {
            Some(s) => m.session == s,
            None => Some(m.agent.as_str()) == agent,
        };
        // (the caller's own write, seq, row)
        let mut ch: Vec<(bool, u64, Value)> = Vec::new();
        let mut by_others: BTreeSet<String> = BTreeSet::new();
        let mut n_others = 0usize;
        // a quiet kind (a mark, FT-715) is never part of a change feed
        for it in v.items.values().filter(|it| !schema.quiet(&it.kind)) {
            for h in it.history.iter().filter(|h| h.seq >= lo) {
                ch.push((mine(&h.meta), h.seq, self.hist_json_pub(v, it.id, h)));
                if !mine(&h.meta) {
                    n_others += 1;
                    by_others.insert(h.meta.agent.clone());
                }
            }
        }
        for list in v.comments.values() {
            for c in list.iter().filter(|c| {
                c.seq >= lo
                    && v.items
                        .get(&c.item)
                        .is_none_or(|it| !schema.quiet(&it.kind))
            }) {
                let mut row = json!({"seq": c.seq, "op": "comment", "agent": c.meta.agent, "t": c.meta.t,
                    "t_local": self.local(c.meta.t), "id": id_str(self, v, c.item),
                    "body": c.body.chars().take(120).collect::<String>()});
                // FT-1478: the role TRON recorded, as history rows carry it,
                // so an outside comment is never labelled as an agent's
                if let Some(r) = v
                    .journal
                    .get(&c.meta.rc)
                    .and_then(|j| j.blob.get("role"))
                    .and_then(Value::as_str)
                {
                    row["role"] = json!(r);
                }
                ch.push((mine(&c.meta), c.seq, row));
                if !mine(&c.meta) {
                    n_others += 1;
                    by_others.insert(c.meta.agent.clone());
                }
            }
        }
        // FT-1483: what others did comes first, so the caller's own writes
        // never push it out of the rows listed or cut to
        ch.sort_by_key(|(own, s, _)| (*own, std::cmp::Reverse(*s)));
        let total = ch.len();
        // FT-800: a digest that survives the cutter: changes per item id
        // (changes by others, all changes) per item; others rank first
        let mut per: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for (own, _, j) in &ch {
            if let Some(id) = j.get("id").and_then(Value::as_str) {
                let n = per.entry(id.to_owned()).or_default();
                n.0 += usize::from(!own);
                n.1 += 1;
            }
        }
        let mut per: Vec<(String, (usize, usize))> = per.into_iter().collect();
        per.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let digest: Vec<Value> = per
            .into_iter()
            .take(DIGEST_TOP)
            .map(|(id, (_, n))| json!({"id": id, "n": n}))
            .collect();
        let recent: Vec<Value> = ch.into_iter().take(limit).map(|(_, _, j)| j).collect();
        // FT-360: `next_since` is the marker the `history` call in `more` uses
        let next_since = if lo == 0 {
            "m:none".to_owned()
        } else {
            format!("m:{floor}")
        };
        // FT-412: `more` is a bool and `next_since` the marker, as in the log
        // feeds. `more_call` is the old {tool, arguments} pointer, kept for
        // one release.
        let mut changes = json!({"since": basis.map(marker_text), "total": total,
            "shown": recent.len(), "recent": recent, "more": total > limit});
        // both kinds there: say how many are the caller's own (listed last)
        if n_others > 0 && total > n_others {
            changes["own"] = json!(total - n_others);
        }
        if total > limit {
            changes["next_since"] = json!(next_since);
            changes["more_call"] = changes_read(&next_since);
        }
        let drift = (basis.is_some() && n_others as u64 >= self.brief_cfg.drift_quiet).then(|| {
            json!({"changes": n_others, "since": basis.map(marker_text),
                "by": by_others.iter().take(5).collect::<Vec<_>>()})
        });

        // plugin sections: needs_flynn first (moved up), the rest in the tail
        let mut needs = Vec::new();
        let mut tail = Vec::new();
        for (k, x) in sections {
            if matches!(
                k.as_str(),
                "needs_flynn_total"
                    | "needs_flynn"
                    | "stalled"
                    | "stalled_total"
                    | "overdue_loops"
                    | "overdue_loops_total"
                    | "overdue"
                    | "overdue_total"
            ) {
                needs.push((k, x));
            } else {
                tail.push((k, x));
            }
        }
        // FT-1122/FT-1125: stalled work, then overdue loops and overdue items,
        // ahead of everything else and never cut
        needs.sort_by_key(|(k, _)| match k.as_str() {
            "stalled_total" => 0,
            "stalled" => 1,
            "overdue_loops_total" => 2,
            "overdue_loops" => 3,
            "overdue_total" => 4,
            "overdue" => 5,
            "needs_flynn_total" => 6,
            _ => 7,
        });

        // open projects (FT-472): the projects plugin lists no kind in the
        // ticket views, so filtering on `listed` hid every project; read them
        // by kind. Open = not closed and not done or dropped; an explicitly
        // unconfirmed project (an agent's suggestion) waits for the owner, and
        // a project from before the field has none.
        let mut projects = Vec::new();
        let mut projects_total = 0usize;
        for it in flynnos_projects::computed::projects(v).filter(|i| {
            i.closed.is_none()
                && !matches!(
                    i.fields.get("status").and_then(Value::as_str),
                    Some("done" | "dropped")
                )
                && i.fields.get("confirm").and_then(Value::as_str) != Some("unconfirmed")
        }) {
            projects_total += 1;
            if projects.len() >= LIST_ROWS {
                continue;
            }
            let comp = if schema.computes(&it.kind, "progress") {
                Some(schema.computed(v, it, now))
            } else {
                None
            };
            let progress = comp.as_ref().and_then(|c| c.get("progress").cloned());
            // FT-1012: what the number counts, short (the rule is in get)
            let basis = comp
                .as_ref()
                .and_then(|c| c.get("progress_basis"))
                .map(|b| {
                    format!(
                        "effort {} of {}",
                        b["effort_done"].as_i64().unwrap_or(0),
                        b["effort_total"].as_i64().unwrap_or(0)
                    )
                });
            let mut row = json!({"id": id_str(self, v, it.id), "name": title_of(it),
                "status": status_of(it), "progress": progress.unwrap_or(Value::Null)});
            if let Some(b) = basis {
                row["progress_basis"] = json!(b);
            }
            projects.push(row);
        }

        // focus: an id, or a name matched case-insensitively
        let focus = req.focus.as_deref().map(|asked| {
            match self.focus_hit(v, asked) {
                None => (
                    json!({"id": null, "asked": asked, "found": false}),
                    Vec::new(),
                    None,
                ),
                Some(it) => {
                    let row = |it: &ItemState| {
                        json!({"id": id_str(self, v, it.id), "kind": it.kind, "title": title_of(it),
                            "status": status_of(it), "v": vtok(it.version)})
                    };
                    // open children, two levels (a project's stages and their steps)
                    let mut kids = Vec::new();
                    let mut level = vec![it.id];
                    for _ in 0..2 {
                        let mut nxt = Vec::new();
                        for p in &level {
                            for k in v.children.get(p).into_iter().flatten() {
                                if let Some(c) =
                                    v.items.get(k).filter(|c| !c.voided && v.is_open(c.id))
                                {
                                    let mut r = row(c);
                                    r["parent"] = json!(id_str(self, v, *p));
                                    kids.push(r);
                                    nxt.push(c.id);
                                }
                            }
                        }
                        level = nxt;
                    }
                    kids.truncate(LIST_ROWS);
                    let mut r = row(it);
                    // the procedures the owner confirmed for this work
                    // (their focus_on names its kind or a tag); none, no key
                    let procs: Vec<Value> = flynnos_records::procedure::for_focus(v, it)
                        .into_iter()
                        .map(|p| {
                            json!({"name": p.name, "version": p.version, "digest": p.digest,
                                "get": format!("{}/{}", crate::skills::REGISTRY, p.name)})
                        })
                        .collect();
                    if !procs.is_empty() {
                        r["procedures"] = json!(procs);
                    }
                    (r, kids, Some(id_str(self, v, it.id)))
                }
            }
        });

        // decision records (F-n) and legacy decisions (D-n) with a history
        // entry after the basis
        let mut decisions: Vec<(u64, Value)> = Vec::new();
        for it in v
            .items
            .values()
            .filter(|i| matches!(i.kind.as_str(), "decision" | "legacy_decision") && !i.voided)
        {
            if let Some(h) = it.history.iter().rev().find(|h| h.seq >= lo) {
                let status = if it.kind == "legacy_decision" {
                    json!("decided")
                } else {
                    status_of(it)
                };
                decisions.push((
                    h.seq,
                    json!({"id": id_str(self, v, it.id), "title": title_of(it),
                        "status": status, "seq": h.seq, "by": h.meta.agent,
                        "prov": self.item_prov(v, it),
                        "words_label": it.fields.get("words_label").cloned().unwrap_or(Value::Null)}),
                ));
            }
        }
        decisions.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        let decisions: Vec<Value> = decisions
            .into_iter()
            .take(LIST_ROWS)
            .map(|(_, j)| j)
            .collect();

        // records for this principal, the focus project's last checkpoint
        let focus_id: Option<String> = focus.as_ref().and_then(|f| f.2.clone());
        you.extend(self.record_you_rows(v, now, agent, focus_id.as_deref()));
        let checkpoint = self.card_checkpoint(v, agent, sid, focus_id.as_deref());

        // these rows always carry a `prov` label; `mark_outside` adds it to
        // the others when the item is from an outside source (FT-1484)
        for (k, x) in needs.iter_mut() {
            if k == "needs_flynn"
                && let Some(a) = x.as_array_mut()
            {
                self.tag_rows(v, a);
            }
        }
        let mut focus = focus;
        if let Some((_, items, _)) = focus.as_mut() {
            self.tag_rows(v, items);
        }
        if let Some(a) = changes.get_mut("recent").and_then(Value::as_array_mut) {
            for r in a.iter_mut() {
                let p = self.brief_cfg.prov_of(
                    r.get("role").and_then(Value::as_str),
                    r.get("agent").and_then(Value::as_str).unwrap_or(""),
                );
                r["prov"] = json!(p);
                // FT-1484: `prov` is the writer's; a change to an outside
                // item may still carry outside text, so say that too
                let outside = r
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| self.outside_item(v, id));
                if outside && p != "outside" {
                    r["item_prov"] = json!("outside");
                }
            }
        }

        let mut computed = match sid {
            Some(s) => retract::compute(s, shown, v),
            None => retract::Computed::default(),
        };
        // a changed procedure is a retraction for whoever loaded it (FT-177)
        let proc_told = match sid {
            Some(s) => self.procedure_retractions(s, v, &mut computed),
            None => Vec::new(),
        };
        let rules = self.rules_for(v, agent, focus_id.as_deref());
        let rules_other = self.rules_left_out(v, agent, focus_id.as_deref());

        let mut g = Gathered {
            marker: v.any_entry.then_some(marker),
            marker_text: head_text,
            now,
            now_local: self.local(now),
            today: self.cfg.time_zone.date(now),
            rules,
            rules_other,
            computed,
            proc_told,
            status: self.status_rows(v, now, basis),
            working_on: self.working_on(v),
            you,
            others,
            needs,
            projects,
            projects_total,
            focus,
            decisions,
            changes,
            digest,
            changes_from: next_since,
            next,
            counts: Value::Object(counts),
            in_progress,
            blocked_total: blocked.len(),
            blocked: blocked.into_iter().take(limit).collect(),
            dangling_total: dangling.len(),
            dangling: dangling.into_iter().take(limit).collect(),
            tail,
            drift,
            checkpoint,
            model: schema.describe(),
            versions: BTreeMap::new(),
        };
        // the version of every item a row names, for the read log
        let mut found = BTreeSet::new();
        for x in [
            json!(g.status),
            json!(g.you),
            json!(g.others),
            json!(g.projects),
            json!(g.decisions),
            g.changes.clone(),
            json!(g.next),
            json!(g.in_progress),
            json!(g.blocked),
            json!(g.tail.iter().map(|(_, x)| x.clone()).collect::<Vec<_>>()),
            json!(g.needs.iter().map(|(_, x)| x.clone()).collect::<Vec<_>>()),
            g.focus
                .as_ref()
                .map_or(Value::Null, |f| json!([f.0.clone(), f.1.clone()])),
        ] {
            ids_in(self, &x, &mut found, "");
        }
        g.versions = found
            .into_iter()
            .filter_map(|i| v.items.get(&i).map(|it| (i, it.version)))
            .collect();
        g
    }
}

/// FT-1126: the `kora_would_tickets` section from Kora's would-have list of
/// the `open_ticket` playbook: the count and the top five (id, device, issue,
/// time). `None` when the list is missing, malformed or empty.
fn kora_would_tickets(v: &Value) -> Option<Value> {
    let rows = v.get("would_haves")?.as_array()?;
    let total = v
        .get("total")
        .and_then(Value::as_u64)
        .unwrap_or(rows.len() as u64);
    let top: Vec<Value> = rows
        .iter()
        .filter(|r| r.get("playbook").and_then(Value::as_str) == Some("open_ticket"))
        .take(5)
        .map(|r| {
            let issue: String = r
                .get("issue")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .chars()
                .take(120)
                .collect();
            json!({"id": r.get("id"), "device": r.get("device"), "issue": issue,
                   "time": r.get("time")})
        })
        .collect();
    if total == 0 || top.is_empty() {
        return None;
    }
    // RL-52: the issue text came from device logs, so it is outside data
    Some(json!({"count": total, "top": top,
        "src": "device logs (outside data)",
        "note": "tickets Kora would have opened (warn mode opens none); triage them"}))
}

/// Cut a status row's `body` to `max` characters and say so (`body_cut`).
fn clip_body(row: &mut Value, max: usize) {
    let Some(b) = row.get("body").and_then(Value::as_str) else {
        return;
    };
    if b.chars().count() > max {
        let b: String = b.chars().take(max).collect();
        row["body"] = json!(b);
        row["body_cut"] = json!(true);
    }
}

/// Shorten the newest status update's body in steps, to [`STATUS_CLIP`] at the
/// least, until `over` says the text fits. Whether anything was cut.
fn cut_status_body(o: &mut Ordered, over: &dyn Fn(&Ordered) -> bool) -> bool {
    let mut cut = false;
    for max in [2000, 1000, 500, STATUS_CLIP] {
        if !over(o) {
            break;
        }
        let Some(mut s) = o.get("status_updates").cloned() else {
            break;
        };
        let Some(row) = s.pointer_mut("/recent/0") else {
            break;
        };
        clip_body(row, max);
        cut |= row.get("body_cut").is_some();
        o.push("status_updates", s);
    }
    cut
}

/// FT-887: what a budget too small for the never-cut parts still drops, one
/// step at a time until the answer fits: the long reference sentences (each
/// one call from being read), the changes digest down to three, and lists
/// that are empty with a total of nothing. Retractions, the safety rules,
/// the header and the lists the caller reads stay.
fn floor_trim(o: &mut Ordered, budget: usize, cut: &mut Vec<String>, real: &mut bool) {
    let over = |o: &Ordered| tokens_of(&o.to_text()) > budget;
    for (block, sub) in [
        ("devices", "use"),
        ("codex", "read_first"),
        ("door", "other"),
        ("next_action", "steps"),
        ("next_action", "why"),
    ] {
        if !over(o) {
            return;
        }
        if let Some(mut h) = o.get(block).cloned()
            && let Some(m) = h.as_object_mut()
            && m.remove(sub).is_some()
        {
            o.push(block, h);
            cut.push(format!("{block}.{sub}"));
        }
    }
    if !over(o) {
        return;
    }
    if let Some(mut ch) = o.get("changes").cloned()
        && let Some(d) = ch.get_mut("digest").and_then(Value::as_array_mut)
        && d.len() > 3
    {
        d.truncate(3);
        o.push("changes", ch);
        cut.push("changes.digest".to_owned());
    }
    compact_sections(o, &over, cut);
    for key in [
        "decisions_since",
        "projects",
        "in_progress",
        "dangling",
        "due_soon",
        "stalled",
        "overdue",
        "you",
        "others",
        "needs_flynn",
        "retractions",
    ] {
        if !over(o) {
            return;
        }
        let total = format!("{key}_total");
        let empty = o
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty);
        let zero = o.get(&total).is_none_or(|t| t.as_u64() == Some(0));
        if empty && zero {
            o.remove(key);
            o.remove(&total);
        }
    }
    // nothing counted: the whole part says nothing
    for key in ["counts", "new_ideas", "unsorted"] {
        if !over(o) {
            return;
        }
        let nothing = o.get(key).is_some_and(|v| {
            v.as_u64() == Some(0)
                || v.as_object().is_some_and(|m| {
                    m.is_empty() || m.get("count").and_then(Value::as_u64) == Some(0)
                })
        });
        if nothing {
            o.remove(key);
            cut.push(format!("{key} (empty)"));
        }
    }
    drop_for_real_ledgers(o, budget, cut, real);
}

/// FT-887: a real ledger is far over a small budget even after the steps
/// above (30 open items of 9 kinds, 13 devices, a long cut list). When the
/// answer is still a quarter over, the kind table shrinks to open totals,
/// the device lines to their names, and what is left that is not the
/// header, the safety rules, the ids of the other rules (no rule disappears,
/// FT-1481), the card, the needs-Flynn rows or the retractions goes, least
/// useful first. Each name is in the cut list and all of it is one `brief`
/// call away.
fn drop_for_real_ledgers(o: &mut Ordered, budget: usize, cut: &mut Vec<String>, real: &mut bool) {
    let tight = |o: &Ordered| tokens_of(&o.to_text()) > budget + budget / 4;
    // only a big ledger (100 or more open items) gets this
    let open: u64 = o
        .get("counts")
        .and_then(Value::as_object)
        .map(|m| {
            m.values()
                .map(|v| v.get("open").and_then(Value::as_u64).unwrap_or(0))
                .sum()
        })
        .unwrap_or(0);
    if open < 100 || !tight(o) {
        return;
    }
    *real = true;
    if let Some(Value::Object(m)) = o.get("counts").cloned() {
        let open: serde_json::Map<String, Value> = m
            .iter()
            .map(|(k, v)| (k.clone(), v.get("open").cloned().unwrap_or(json!(0))))
            .collect();
        o.push("counts", Value::Object(open));
        cut.push("counts".to_owned());
    }
    if let Some(mut d) = o.get("devices").cloned()
        && let Some(Value::Array(off)) = d.get_mut("off")
    {
        for l in off.iter_mut() {
            if let Some(t) = l.as_str()
                && let Some(i) = t.find(" (")
            {
                *l = json!(t[..i]);
            }
        }
        o.push("devices", d);
    }
    for key in [
        "rules_scopes",
        "codex",
        "drift",
        "kora",
        "github",
        "review",
        "working_on",
        "projects",
        "projects_total",
        "unsorted",
        "status_updates",
        "next_action",
        "check_live",
        "new_ideas",
        "kora_would_tickets",
        "counts",
        "changes",
    ] {
        if !tight(o) {
            return;
        }
        // FT-1780: the card shows these, so they shrink instead of going:
        // an absent one reads as "working on nothing", "last update none"
        if matches!(key, "working_on" | "status_updates") {
            if let Some(x) = o.get(key) {
                let slim = for_the_card(key, x);
                if slim != *x {
                    o.push(key, slim);
                    cut.push(key.to_owned());
                }
            }
            continue;
        }
        if o.remove(key).is_some() {
            cut.push(key.to_owned());
        }
    }
}

/// What the card shows of `working_on` or `status_updates`, and no more: the
/// count of tickets in doing; the newest update's id and title, its age and
/// how many are new.
fn for_the_card(key: &str, x: &Value) -> Value {
    if key == "working_on" {
        return json!({"total": x["total"]});
    }
    let mut out = x.clone();
    if let Some(Value::Array(rows)) = x.get("recent") {
        out["recent"] = rows
            .iter()
            .take(1)
            .map(|r| {
                let mut r = id_and_title(r);
                if let Some(t) = r["title"].as_str() {
                    r["title"] = json!(t.chars().take(CARD_TITLE).collect::<String>());
                }
                r
            })
            .collect();
    }
    out
}

/// FT-887: the last trims at a small budget on a big ledger. Devices are two
/// numbers; empty lists, zeros and empty strings go; so do the sentences and
/// blocks that only repeat what the card or one read says. The card, the
/// safety rules, the needs-Flynn rows and the retractions are not touched,
/// and what the cockpit card shows stays (FT-1780).
/// Each name goes in the cut list.
fn final_trims(o: &mut Ordered, cut: &mut Vec<String>) {
    if let Some(d) = o.get("devices").cloned() {
        let off = d.get("off").and_then(Value::as_array);
        let down = off.map_or(0, |l| {
            l.iter()
                .filter(|l| l.as_str().is_some_and(|t| t.ends_with(": down")))
                .count()
        });
        let off = off.map_or(0, Vec::len) - down;
        let up = d.get("up").cloned().unwrap_or(json!(0));
        let mut slim = json!({"up": up, "off_total": off});
        if down > 0 {
            slim["down_total"] = json!(down);
        }
        o.push("devices", slim);
    }
    // health keeps whether the card is signed (FT-1780), and `safe` only
    // when the card does not say it
    let card_safe = o.get("card").and_then(|c| c.get("safe")).cloned();
    if let Some(h) = o.get("health").cloned() {
        let mut slim = serde_json::Map::new();
        if let Some(sf) = h.get("safe")
            && card_safe.as_ref() != Some(sf)
        {
            slim.insert("safe".into(), sf.clone());
        }
        for k in ["card", "rules_missing"] {
            if let Some(x) = h.get(k) {
                slim.insert(k.into(), x.clone());
            }
        }
        // the warning light stays on at any budget (FT-2016)
        let lines: Vec<&Value> = h["why"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w.as_str().is_some_and(|w| w.contains(' ')))
            .collect();
        if !lines.is_empty() {
            slim.insert("why".into(), json!(lines));
        }
        if slim.is_empty() {
            o.remove("health");
        } else {
            o.push("health", Value::Object(slim));
        }
        cut.push("health".to_owned());
    }
    for k in [
        "model",
        "model_v",
        "door",
        "home_zone",
        "now_local",
        "rules_note",
    ] {
        if o.remove(k).is_some() {
            cut.push(k.to_owned());
        }
    }
    let empty: Vec<String> = o
        .keys()
        .filter(|k| {
            // the card and the rules are whole whatever they hold
            !matches!(
                *k,
                "card" | "rules" | "needs_flynn" | "retractions" | "cut_read" | "cut"
            ) && o.get(k).is_some_and(|v| {
                v.as_array().is_some_and(Vec::is_empty)
                    || v.as_str() == Some("")
                    || (k.ends_with("_total") && *k != "needs_flynn_total" && v.as_u64() == Some(0))
            })
        })
        .map(str::to_owned)
        .collect();
    for k in empty {
        o.remove(&k);
    }
    // an empty retraction list says nothing; one with a row stays whole
    if o.get("retractions")
        .is_some_and(|v| v.as_array().is_some_and(Vec::is_empty))
    {
        o.remove("retractions");
    }
}

/// What overflowed a budget that the never-cut parts exceed: each of them
/// with its size, biggest first.
fn over_budget_why(o: &Ordered, budget: usize) -> String {
    let mut sizes: Vec<(String, usize)> = o
        .keys()
        .filter(|k| !matches!(*k, "cut" | "cut_read" | "over_budget"))
        .filter_map(|k| o.get(k).map(|v| (k.to_owned(), tokens_of(&v.to_string()))))
        .collect();
    sizes.sort_by_key(|s| std::cmp::Reverse(s.1));
    let top: Vec<String> = sizes
        .iter()
        .take(4)
        .map(|(k, n)| format!("{k} {n}"))
        .collect();
    format!(
        "never cut, in tokens (budget {budget}): {}; the rest is one brief call away",
        top.join(", ")
    )
}

/// The parts [`compact_sections`] turns into counts; they share one read.
const COMPACTED: &[&str] = &[
    "stalled",
    "in_progress",
    "kora_would_tickets",
    "new_ideas",
    "status_updates",
    "review",
    "kora",
    "working_on",
    "check_live",
    "github",
];

/// Whether `x` is big enough that turning it into a count pays for the
/// words that say so.
fn worth_counting(x: &Value) -> bool {
    tokens_of(&x.to_string()) > 40
}

/// FT-887: under a small budget the sections that hold rows become their
/// counts, one read away (the cut list says which, `cut_read` gives the
/// call). The retractions stay whole (FT-1661: the ones shown once close with
/// this brief, so a count would lose them), as do the safety rules, the header
/// and the card.
fn compact_sections(o: &mut Ordered, over: &dyn Fn(&Ordered) -> bool, cut: &mut Vec<String>) {
    if !over(o) {
        return;
    }
    // what waits on Flynn is never cut: its rows stay, each as id and title
    if let Some(Value::Array(rows)) = o.get("needs_flynn").cloned()
        && rows
            .iter()
            .any(|r| r.as_object().is_some_and(|m| m.len() > 2))
    {
        let short: Vec<Value> = rows.iter().map(id_and_title).collect();
        o.push("needs_flynn", json!(short));
    }
    // lists that have a total beside them become the total
    for key in ["stalled", "in_progress"] {
        if !over(o) {
            return;
        }
        let total = format!("{key}_total");
        let n = o.get(key).and_then(Value::as_array).map(Vec::len);
        if let Some(n) = n.filter(|n| *n > 0) {
            if o.get(&total).is_none() {
                o.push(&total, json!(n));
            }
            o.remove(key);
            cut.push(key.to_owned());
        }
    }
    // blocks whose rows go and whose count stays
    for (key, drop) in [
        ("kora_would_tickets", vec!["top", "note", "src"]),
        ("new_ideas", vec!["newest"]),
        ("review", vec!["top", "all"]),
        ("kora", vec!["top", "more"]),
        ("working_on", vec!["items"]),
        ("check_live", vec!["items"]),
        ("github", vec!["open_prs", "stale_prs", "since"]),
    ] {
        if !over(o) {
            return;
        }
        if let Some(mut h) = o.get(key).cloned()
            && worth_counting(&h)
            && let Some(m) = h.as_object_mut()
        {
            let mut any = false;
            for d in drop {
                any |= m.remove(d).is_some();
            }
            if any {
                o.push(key, h);
                cut.push(key.to_owned());
            }
        }
    }
    // the newest status update stays as an id and a title
    if over(o)
        && let Some(mut s) = o.get("status_updates").cloned()
        && worth_counting(&s)
        && let Some(m) = s.as_object_mut()
        && let Some(Value::Array(rows)) = m.remove("recent")
    {
        let one: Vec<Value> = rows.iter().take(1).map(id_and_title).collect();
        m.insert("recent".into(), json!(one));
        o.push("status_updates", s);
        cut.push("status_updates".to_owned());
    }
}

/// A row cut to its id and title. The `outside` label stays with the title
/// (FT-1484).
fn id_and_title(r: &Value) -> Value {
    let mut short = json!({"id": r["id"], "title": r["title"]});
    if r["prov"] == "outside" {
        short["prov"] = json!("outside");
    }
    short
}

/// The changed labels of one retraction row, at most [`RETRACTION_CHANGED`]
/// of [`RETRACTION_LABEL`] characters each, and then how many more there are.
fn changed_labels(all: &[String]) -> Vec<String> {
    let mut out: Vec<String> = all
        .iter()
        .take(RETRACTION_CHANGED)
        .map(|l| {
            if l.chars().count() <= RETRACTION_LABEL {
                return l.clone();
            }
            let mut short: String = l.chars().take(RETRACTION_LABEL - 1).collect();
            short.push('…');
            short
        })
        .collect();
    if all.len() > out.len() {
        out.push(format!("+{} more", all.len() - out.len()));
    }
    out
}

/// The `history` call that reads the changes after `from`.
fn changes_read(from: &str) -> Value {
    if from == "m:none" {
        json!({"tool": "history", "arguments": {"limit": 50}})
    } else {
        json!({"tool": "history", "arguments": {"since": from, "limit": 50}})
    }
}

/// The call that reads a part the budget cut in full (FT-1048), for the
/// parts that have one.
fn cut_read(part: &str) -> Option<Value> {
    let find = |q: Value| json!({"tool": "find", "arguments": {"queries": [q]}});
    Some(match part {
        "model" => json!({"tool": "get", "arguments": {"ids": ["@kinds"]}}),
        "rules" => find(json!({"kinds": ["rule"]})),
        "next" => find(json!({"filter": {"ready": true}, "order": "-urgency"})),
        "blocked" => find(json!({"filter": {"blocked": true}})),
        "working_on.items" => find(json!({"filter": {"status": "doing"}})),
        "projects" => find(json!({"kinds": ["project"]})),
        "status_updates.recent" => {
            find(json!({"kinds": ["status_update"], "order": "-created", "limit": 3}))
        }
        "devices.list" => json!({"tool": "get", "arguments": {"ids": ["@devices"]}}),
        "others" => json!({"tool": "get", "arguments": {"ids": ["@sessions"]}}),
        "dangling" | "kora.top" | "devices.your_jobs" | "you" | "github.open_prs"
        | "github.stale_prs" | "check_live.items" => {
            json!({"tool": "brief", "arguments": {"budget": BUDGET_MAX}})
        }
        _ => return None,
    })
}

/// Trim rows from the bottom of lists until the text fits `budget` tokens,
/// in the order the spec fixes. The first 14 keys and the card are never cut,
/// and the `rules` block is not counted (C-27) unless `count_rules`.
/// Returns the names of the lists that lost rows.
fn cut_to_budget(
    o: &mut Ordered,
    budget: usize,
    tail_keys: &[String],
    count_rules: bool,
) -> Vec<String> {
    let mut cut: Vec<String> = Vec::new();
    // C-27: under the default budget the `rules` block is part of the cached
    // prefix and not counted. A budget the caller set counts it (FT-567).
    let rules_tokens = if count_rules {
        0
    } else {
        o.get("rules").map_or(0, |r| tokens_of(&r.to_string()))
    };
    let over = |o: &Ordered| tokens_of(&o.to_text()).saturating_sub(rules_tokens) > budget;
    if !over(o) {
        return cut;
    }
    // FT-887: the long reference parts go first: old device jobs, the raw
    // Kora lines and the device lines (their totals stay, and each is one
    // call away), so a small budget keeps the work rows (overdue first)
    let mut order: Vec<(&str, usize)> = vec![
        ("devices.your_jobs", 0),
        ("kora.top", 0),
        ("devices.list", 0),
    ];
    // then the legacy tail lists: blocked, dangling, then the plugin lists
    order.extend([("blocked", 0), ("dangling", 0)]);
    for k in tail_keys {
        if k != "needs_flynn" {
            order.push((k.as_str(), 0));
        }
    }
    order.extend([
        ("next", 0),
        // FT-1157: Bosun's live-check rows (`total` stays, one read away)
        ("check_live.items", 0),
        // the names the card shows stay (FT-738)
        ("working_on.items", WORKING_FLOOR),
        ("changes.recent", 0),
        ("decisions_since", 0),
        // FT-886: what the caller asked to focus on keeps its first rows
        ("focus_items", FOCUS_FLOOR),
        ("projects", 0),
        ("others", 0),
        ("github.open_prs", 0),
        ("github.stale_prs", 0),
        ("github.since", 0),
        // the older ones go, the newest stays (its body shortened if it must)
        ("status_updates.recent", 1),
        ("status_updates.body", 0),
        ("needs_flynn", NEEDS_FLOOR),
        ("you", 0),
    ]);
    for (name, floor) in order {
        if !over(o) {
            break;
        }
        if name == "status_updates.body" {
            if cut_status_body(o, &over) {
                cut.push(name.to_owned());
            }
            continue;
        }
        // FT-887: the device lines shrink to a count and the ones that are
        // off (all one call away); the jobs that are done go before the rest
        if name == "devices.list" {
            if let Some(mut d) = o.get("devices").cloned()
                && let Some(m) = d.as_object_mut()
                && let Some(Value::Array(lines)) = m.remove("list")
            {
                let off: Vec<Value> = lines
                    .iter()
                    .filter(|l| {
                        l.as_str().is_some_and(|t| {
                            t.ends_with(": off")
                                || t.ends_with(": down")
                                || t.contains("waiting for Flynn")
                        })
                    })
                    .cloned()
                    .collect();
                m.insert("up".into(), json!(lines.len() - off.len()));
                m.insert("off".into(), json!(off));
                o.push("devices", d);
                cut.push(name.to_owned());
            }
            continue;
        }
        if name == "devices.your_jobs"
            && let Some(mut d) = o.get("devices").cloned()
            && let Some(m) = d.as_object_mut()
            && let Some(rows) = m.get_mut("your_jobs").and_then(Value::as_array_mut)
        {
            let n = rows.len();
            rows.retain(|r| matches!(r["state"].as_str(), Some("running" | "past_limit")));
            if rows.len() != n {
                if rows.is_empty() {
                    m.remove("your_jobs");
                    m.remove("your_jobs_use");
                }
                o.push("devices", d);
                cut.push(name.to_owned());
                continue;
            }
        }
        // `block.list`: a list inside an object (changes.recent, github.since)
        let (key, sub) = match name.split_once('.') {
            Some((k, s)) => (k, Some(s)),
            None => (name, None),
        };
        let Some(mut holder) = o.get(key).cloned() else {
            continue;
        };
        let len = |h: &Value| -> Option<usize> {
            match sub {
                Some(s) => h.get(s)?.as_array().map(Vec::len),
                None => h.as_array().map(Vec::len),
            }
        };
        let Some(before) = len(&holder) else {
            continue;
        };
        let mut n = before;
        while n > floor {
            let list = match sub {
                Some(s) => holder.get_mut(s).and_then(Value::as_array_mut),
                None => holder.as_array_mut(),
            };
            if let Some(l) = list {
                l.pop();
            }
            n -= 1;
            if name == "changes.recent" {
                holder["shown"] = json!(n);
            }
            o.push(key, holder.clone());
            if !over(o) {
                break;
            }
        }
        if n < before {
            cut.push(name.to_owned());
        }
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Value {
        json!(
            (0..n)
                .map(|i| json!({"id": format!("FT-{i}")}))
                .collect::<Vec<_>>()
        )
    }

    /// FT-738: the first brief of a new connection is full, and the card
    /// still names what is being worked on.
    #[test]
    fn kora_would_tickets_reads_defensively() {
        // FT-1154: labelled as outside data, like the `kora` section
        let one = json!({"total": 1, "would_haves": [{"id": "w", "playbook": "open_ticket", "issue": "x"}]});
        assert_eq!(
            kora_would_tickets(&one).unwrap()["src"],
            "device logs (outside data)"
        );
        assert!(kora_would_tickets(&json!({})).is_none());
        assert!(kora_would_tickets(&json!({"would_haves": "x"})).is_none());
        assert!(kora_would_tickets(&json!({"total": 0, "would_haves": []})).is_none());
        let rows: Vec<Value> = (0..7)
            .map(|i| json!({"id": format!("w{i}"), "playbook": "open_ticket", "device": "DV-1", "issue": "disk"}))
            .collect();
        let s = kora_would_tickets(&json!({"total": 7, "would_haves": rows})).unwrap();
        assert_eq!(s["count"], json!(7));
        assert_eq!(s["top"].as_array().unwrap().len(), 5);
        // rows of another playbook are not tickets
        let other = json!({"total": 1, "would_haves": [{"id": "x", "playbook": "restart"}]});
        assert!(kora_would_tickets(&other).is_none());
    }

    /// FT-1661: a retraction row is never cut, so its list of changed fields
    /// has a cap of its own.
    #[test]
    fn a_retraction_row_names_eight_changed_fields_and_counts_the_rest() {
        let all: Vec<String> = (0..11).map(|i| format!("f{i}")).collect();
        assert_eq!(changed_labels(&all[..8]), all[..8]);
        let capped = changed_labels(&all);
        assert_eq!(capped[..8], all[..8]);
        assert_eq!(capped[8..], ["+3 more"]);
        // a long name is clipped, one at the limit is not
        let names = ["n".repeat(40), "n".repeat(41)];
        let clipped = changed_labels(&names);
        assert_eq!(clipped[0], names[0]);
        assert_eq!(clipped[1], format!("{}…", "n".repeat(39)));
    }

    /// FT-1157: Bosun's `check_live` rows are cut like the other lists, the
    /// total stays, and `cut_read` says how to read them in full.
    #[test]
    fn check_live_rows_are_cut_to_fit_and_say_how_to_read_them() {
        let mut o = Ordered::new();
        o.push("check_live", json!({"total": 10, "items": list(10)}));
        o.push("others", list(400));
        let cut = cut_to_budget(&mut o, BUDGET_MIN, &[], false);
        assert!(cut.iter().any(|c| c == "check_live.items"), "{cut:?}");
        assert_eq!(o.get("check_live").unwrap()["total"], 10);
        assert!(cut_read("check_live.items").is_some());
    }

    /// FT-1668: a last comment that says stop or wait is heard.
    #[test]
    fn says_wait_hears_stop_wait_and_wake() {
        for yes in [
            "stop Forge for now",
            "Relayed: \"stop this for now\"",
            "Parked. WAKE: the part arrives -> fit it",
            "Please hold this for now",
            "Done so far. Wait for the owner's yes.",
            "- do not restart until the quote is in",
            "Lead 12-01 10:15, in the planning chat (relayed): \"I will ask the other \
             crew to stop the Kiln for now and finish what we have.\" So do not restart \
             Kiln rounds because the list shows this epic as stalled.",
            "The lead said don't restart it",
            "So, stop the run",
            "Merged. Then wait for the part",
            "for now, hold this",
            "But pause after the first pass",
        ] {
            assert!(says_wait(yes), "{yes}");
        }
        for no in [
            "Fix: stop the leak",
            "We should stop using the old path",
            "Stopped at step 3; resume with the tests",
            "Stop-gate is fixed",
            "Holding up well, carry on",
            "go ahead",
            "So we stopped using it",
            "Sort the parts, then carry on",
        ] {
            assert!(!says_wait(no), "{no}");
        }
    }

    /// FT-1132: one next action, in order: a claim you hold, stalled work, a
    /// live check, then the top ready ticket; each with steps.
    #[test]
    fn next_action_picks_one_thing_in_order_with_steps() {
        let you = vec![json!({"type":"claim","id":"cl-4","items":["FT-9"],"expires_in_s":60})];
        let stalled = json!([{"id":"FT-7","title":"x"}]);
        let live = json!({"total":1,"items":[{"id":"FT-5","title":"y"}]});
        let next = vec![json!({"id":"FT-3","title":"z"})];
        let a = next_action(&you, Some(&stalled), Some(&live), &next).unwrap();
        assert_eq!(a["kind"], "resume");
        assert_eq!(a["item"], "FT-9");
        assert_eq!(a["claim"], "cl-4");
        let steps = a["steps"].as_array().unwrap();
        assert!(steps.len() >= 3);
        assert!(steps[0].as_str().unwrap().contains("FT-9"));
        assert!(steps[2].as_str().unwrap().contains("WAKE:"));
        let a = next_action(&[], Some(&stalled), Some(&live), &next).unwrap();
        assert_eq!(
            (a["kind"].as_str(), a["item"].as_str()),
            (Some("restart"), Some("FT-7"))
        );
        let a = next_action(&[], Some(&json!([])), Some(&live), &next).unwrap();
        assert_eq!(
            (a["kind"].as_str(), a["item"].as_str()),
            (Some("check_live"), Some("FT-5"))
        );
        let a = next_action(&[], None, None, &next).unwrap();
        assert_eq!(
            (a["kind"].as_str(), a["item"].as_str()),
            (Some("start"), Some("FT-3"))
        );
        assert!(next_action(&[], None, None, &[]).is_none());
    }

    #[test]
    fn a_full_brief_keeps_three_names_being_worked_on() {
        let mut o = Ordered::new();
        o.push("next", list(20));
        o.push("working_on", json!({"total": 9, "items": list(5)}));
        o.push("others", list(400));
        let cut = cut_to_budget(&mut o, BUDGET_MIN, &[], false);
        assert!(cut.iter().any(|c| c == "working_on.items"), "{cut:?}");
        let w = o.get("working_on").expect("it stays");
        assert_eq!(w["total"], 9);
        assert_eq!(w["items"], list(3));
    }

    /// FT-887: device lines, old jobs and raw Kora lines go before the
    /// overdue rows; FT-886: the focus rows keep their first five.
    #[test]
    fn reference_parts_go_before_work_rows_and_focus_keeps_five() {
        let line = |i: usize| {
            json!(format!(
                "DV-{i} a long synthetic device line {}",
                "x".repeat(60)
            ))
        };
        let mut o = Ordered::new();
        o.push(
            "devices",
            json!({"total": 30, "list": (0..30).map(line).collect::<Vec<_>>(),
                   "your_jobs": list(6)}),
        );
        o.push(
            "kora",
            json!({"top": (0..10).map(line).collect::<Vec<_>>()}),
        );
        o.push("focus_items", list(40));
        o.push("overdue", list(3));
        o.push("cut", json!([]));
        let budget = tokens_of(&o.to_text()) - 900;
        let tail = vec!["overdue".to_owned()];
        let cut = cut_to_budget(&mut o, budget, &tail, false);
        assert_eq!(
            cut,
            ["devices.your_jobs", "kora.top", "devices.list"],
            "{cut:?}"
        );
        assert_eq!(o.get("overdue"), Some(&list(3)));
        assert_eq!(o.get("devices").unwrap()["total"], 30);
        // a tiny budget: the overdue rows go, five focus rows stay
        let cut = cut_to_budget(&mut o, BUDGET_MIN / 10, &tail, false);
        assert!(cut.iter().any(|c| c == "focus_items"), "{cut:?}");
        assert_eq!(o.get("focus_items"), Some(&list(5)));
    }

    /// C-27: a long `rules` block does not make the cutter drop rows, and the
    /// rules themselves are never cut.
    #[test]
    fn the_rules_block_is_outside_the_budget() {
        let big = json!(
            (0..60)
                .map(
                    |i| json!({"id": format!("RL-{i}"), "str": "must", "scope": "all",
                    "text": "x".repeat(280), "src": "F-1"})
                )
                .collect::<Vec<_>>()
        );
        let mut o = Ordered::new();
        o.push("rules", big.clone());
        o.push("next", list(5));
        o.push("cut", json!([]));
        let tokens_all = tokens_of(&o.to_text());
        let budget = BUDGET_MIN;
        assert!(tokens_all > 4 * budget, "the rules alone are over budget");
        let cut = cut_to_budget(&mut o, budget, &[], false);
        assert!(cut.is_empty(), "nothing is cut for the rules: {cut:?}");
        assert_eq!(o.get("rules"), Some(&big));
        // a list that is itself too long still loses rows
        let mut o = Ordered::new();
        o.push("rules", big);
        o.push("next", list(400));
        o.push("cut", json!([]));
        let cut = cut_to_budget(&mut o, budget, &[], false);
        assert_eq!(cut, vec!["next".to_owned()]);
    }

    #[test]
    fn scopes_per_surface_and_the_focus_project() {
        let cfg = BriefCfg::default();
        assert_eq!(cfg.scopes_for(Some("desk-a")), ["all", "pm"]);
        assert_eq!(cfg.scopes_for(Some("phone")), ["all", "pm"]);
        assert_eq!(cfg.scopes_for(Some("remote-claude")), ["all", "pm"]);
        assert_eq!(cfg.scopes_for(Some("runner")), ["all", "code"]);
        assert_eq!(cfg.scopes_for(Some("someone")), ["all"]);
        assert_eq!(cfg.scopes_for(None), ["all"]);
    }

    #[test]
    fn prov_labels() {
        let mut cfg = BriefCfg::default();
        // the principals list never changes a label
        for list in [vec![], vec!["desk-a".to_owned()]] {
            cfg.principals = list;
            for who in ["desk-a", "bot-x", "remote-claude", "claude", "importer", ""] {
                assert_eq!(cfg.prov_of(Some("agent"), who), "agent", "{who}");
                assert_eq!(cfg.prov_of(None, who), "agent", "{who}");
            }
            assert_eq!(cfg.prov_of(Some("owner"), "owner-cli"), "owner");
            assert_eq!(cfg.prov_of(Some("owner"), "remote-claude"), "owner");
            assert_eq!(cfg.prov_of(Some("human"), "flynn"), "flynn");
            assert_eq!(cfg.prov_of(Some("connector"), "desk-a"), "outside");
            assert_eq!(cfg.prov_of(Some("connector"), "conn:x"), "outside");
        }
    }

    /// FT-887, from the shape of the live brief at budget 800: 13 devices (4
    /// off) with 3 past-limit jobs, 196 dangling links, 4 blocked, the empty
    /// lists and zeros, the model sentence, door, health and the clock.
    #[test]
    fn the_live_shape_loses_devices_empties_and_the_repeats() {
        let rule = |id: &str, n: usize| {
            json!({"id": id, "scope": "all", "src": "F-1", "str": "safety",
                "text": "synthetic safety rule text ".repeat(n)})
        };
        let rules = json!([
            rule("RL-49", 10),
            rule("RL-51", 9),
            rule("RL-52", 12),
            rule("RL-55", 9),
            rule("RL-60", 12)
        ]);
        let needs = json!([
            {"id": "FT-111", "title": "synthetic ticket one: a long title that waits for the owner to decide"},
            {"id": "FT-121", "title": "synthetic ticket two: another long title that waits for the owner"},
            {"id": "FT-787", "title": "synthetic ticket three: a third long title that waits for the owner"},
            {"id": "FT-859", "title": "synthetic ticket four: a fourth long title that waits for the owner"}]);
        let card = json!({"actor": "desk-a", "card": "flynnos-card/1", "checkpoint": null,
            "focus": null, "goal": "", "kid": "k-synth001", "marker": "m:100",
            "rules_top": [], "rules_v": "r-synth001", "safe": "yes", "session": "s-1-synth",
            "sig": "c3ludGhldGljLXNpZ25hdHVyZS1zeW50aGV0aWMtc2lnbmF0dXJlLXN5bnRoZXRpYy1zaWduYXR1cmUtc3ludGhldGljLXNpZ25hdHVyZQ==",
            "t": 1_796_472_000_000_i64});
        let jobs: Vec<Value> = (0..3)
            .map(|i| {
                json!({"job": format!("J-{i}"), "device": "DV-1", "state": "past_limit",
                "exit": null, "age": "3d", "session": format!("s-{i}-synthetic")})
            })
            .collect();
        let mut o = Ordered::new();
        o.push("v", json!("brief/2"));
        o.push("home_zone", json!("America/Phoenix"));
        o.push("model_v", json!("mv-synth001"));
        o.push("model", json!("model cut: get @kinds reads it; brief with budget >= 15936 brings it with every list"));
        o.push("rules", rules.clone());
        o.push("rules_note", json!("rules cut to fit budget 800: safety in full, the rest ids only in rules_short (get @rule/<id>); budget >= 9849, no rules_v, brings all"));
        o.push("card", card.clone());
        o.push("goal", json!(""));
        o.push("health", json!({"card": "signed", "gate_mode": "warn", "safe": "yes", "verified_to": null, "why": []}));
        o.push("door", json!({"lacks": ["upload by path (files on the box, not yours): send base64"], "this": "remote"}));
        o.push("now_local", json!("2026-12-05T05:00:00.000-07:00"));
        o.push("needs_flynn", needs.clone());
        o.push("needs_flynn_total", json!(4));
        o.push("retractions", json!(["r:12:FT-1", "r:15:FT-2"]));
        o.push("blocked", json!([]));
        o.push("blocked_total", json!(4));
        o.push("dangling", json!([]));
        o.push("dangling_total", json!(196));
        o.push("next", json!([]));
        o.push("stalled_total", json!(0));
        o.push("devices", json!({"off": ["DV-4 synth-a (a long synthetic job; Synthetic Linux): off", "DV-5 synth-b", "DV-8 synth-c", "DV-14 synth-d"],
            "total": 13, "up": 9, "your_jobs": jobs,
            "your_jobs_use": "running ones: {\"do\":\"check\",\"job\":\"J-41\"} waits up to wait_s (default 30, at most 45) for the end"}));
        o.push(
            "counts",
            json!({"idea": {"open": 30, "closed": 9}, "task": {"open": 100, "closed": 40},
            "bug": {"open": 40, "closed": 12}}),
        );
        let mut cut = vec!["model".to_owned(), "rules".to_owned(), "devices".to_owned()];
        let mut real = false;
        drop_for_real_ledgers(&mut o, 800, &mut cut, &mut real);
        assert!(real);
        final_trims(&mut o, &mut cut);
        // devices are two numbers
        assert_eq!(o.get("devices"), Some(&json!({"up": 9, "off_total": 4})));
        // no empty list, empty string, zero total or repeat is left
        for k in [
            "blocked",
            "dangling",
            "next",
            "goal",
            "stalled_total",
            "model",
            "model_v",
            "door",
            "home_zone",
            "now_local",
            "rules_note",
        ] {
            assert!(o.get(k).is_none(), "{k} is still there: {}", o.to_text());
        }
        // health keeps what the card shows and nothing else (FT-1780)
        assert_eq!(o.get("health"), Some(&json!({"card": "signed"})));
        // what stays whole: the totals that are not zero, the card, the
        // safety rules, the needs-Flynn rows, the ack retractions
        assert_eq!(o.get("dangling_total"), Some(&json!(196)));
        assert_eq!(o.get("blocked_total"), Some(&json!(4)));
        assert_eq!(o.get("card"), Some(&card));
        assert_eq!(o.get("rules"), Some(&rules));
        assert_eq!(o.get("needs_flynn"), Some(&needs));
        assert_eq!(
            o.get("retractions"),
            Some(&json!(["r:12:FT-1", "r:15:FT-2"]))
        );
        // what is left is the never-cut parts plus a few lines: the rules,
        // card and needs-Flynn rows alone are most of 1000 tokens, so the
        // honest bound is their size and the why names them
        let used = tokens_of(&o.to_text());
        assert!(used <= 1500, "{used} tokens: {}", o.to_text());
        let why = over_budget_why(&o, 800);
        assert!(why.contains("rules") && why.contains("budget 800"), "{why}");
    }

    /// FT-1780: what the card shows survives the deepest trim.
    #[test]
    fn a_floor_budget_keeps_what_the_card_shows() {
        let long = "synthetic words ".repeat(100);
        let mut o = Ordered::new();
        o.push("counts", json!({"task": {"open": 200, "closed": 1}}));
        o.push("needs_flynn", json!([]));
        o.push("needs_flynn_total", json!(0));
        o.push(
            "working_on",
            json!({"total": 6, "items": [{"id": "FT-1", "title": long}]}),
        );
        o.push(
            "status_updates",
            json!({"total": 2, "new": 1, "newest_age_s": 60,
                "recent": [{"id": "SU-2", "title": "Synthetic two", "body": long},
                           {"id": "SU-1", "title": "Synthetic one"}]}),
        );
        o.push("filler", json!(long));
        let mut cut = Vec::new();
        let mut real = false;
        drop_for_real_ledgers(&mut o, 500, &mut cut, &mut real);
        final_trims(&mut o, &mut cut);
        assert_eq!(o.get("working_on"), Some(&json!({"total": 6})));
        assert_eq!(
            o.get("status_updates"),
            Some(&json!({"total": 2, "new": 1, "newest_age_s": 60,
                "recent": [{"id": "SU-2", "title": "Synthetic two"}]}))
        );
        assert_eq!(o.get("needs_flynn_total"), Some(&json!(0)));
    }

    /// FT-2016: at the deepest trim the limit sentence stays, the codes go.
    #[test]
    fn a_floor_budget_keeps_the_limit_sentence() {
        let line = "FlynnOS is using 52 of 64 tasks: close to its limit";
        let mut o = Ordered::new();
        o.push(
            "health",
            json!({"safe": "partial", "why": ["card_unsigned", line]}),
        );
        final_trims(&mut o, &mut Vec::new());
        assert_eq!(o.get("health").unwrap()["why"], json!([line]));
    }

    /// FT-1486 (MCPBR-12): the sent-marks of a dropped session go with it.
    #[test]
    fn sent_marks_of_a_dropped_session_are_forgotten() {
        let zone = flynnos_platform::HomeZone::default();
        let clock = Arc::new(flynnos_items::store::ManualClock::new(1_796_472_000_000));
        let tron = flynnos_tron::Tron::boot(
            disc_store_file::MemStore::new(),
            crate::default_plugins(&zone).unwrap(),
            flynnos_tron::TronConfig::default(),
            clock.clone(),
            Arc::new(flynnos_items::store::CounterRng::default()),
        )
        .unwrap();
        let sx = flynnos_sextant::Sextant::open(
            Box::new(flynnos_sextant::MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(flynnos_items::store::CounterRng::default()),
            flynnos_sextant::SextantConfig::default(),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            crate::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_sextant(Arc::new(sx))
        .with_brief_cfg(BriefCfg::default());
        let who = crate::Ident {
            actor: Some(flynnos_items::model::Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: crate::core::Door::Local,
            scopes: None,
        };
        core.briefing(&who, None, BUDGET_MAX);
        clock.advance(100 * 24 * 3_600_000);
        core.sextant.as_ref().unwrap().maintain();
        core.briefing(&who, None, BUDGET_MAX);
        assert_eq!(core.brief_cfg.rules_sent.lock().unwrap().len(), 1);
        assert_eq!(core.brief_cfg.model_sent.lock().unwrap().len(), 1);
    }
}
