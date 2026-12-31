//! `get @session/<handle>`: one session's sheet, and what the wake pack's
//! `yours` part is made of (ledger lane 2C). It is read from the ledger and
//! the session store, so a session that died without a word still has one.
//!
//! Shape only: ids, receipts, claim leases and job states. No claim token or
//! note, no comment text, no command and no argument value.

use crate::core::{Core, Ident, PLAN_TTL_MS, id_str};
use flynnos_devices::plugin::Scope as Devices;
use flynnos_items::model::{ClaimRec, JournalRec, View};
use flynnos_sextant::Session;
use flynnos_sextant::state::parse_handle;
use flynnos_tron::interim::reach::{job_id, jobs_by_view};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The most rows of each list.
#[derive(Clone, Copy)]
pub(crate) struct Caps {
    pub writes: usize,
    pub claims: usize,
    pub jobs: usize,
}

/// The sheet's caps, largest first: the first that fits `max_bytes` is used.
const SHEET: [Caps; 3] = [
    Caps {
        writes: 40,
        claims: 20,
        jobs: 20,
    },
    Caps {
        writes: 10,
        claims: 8,
        jobs: 8,
    },
    Caps {
        writes: 3,
        claims: 3,
        jobs: 3,
    },
];

/// The ids one write's row names.
const ROW_IDS: usize = 8;

/// The jobs of the agent looked through for this session's.
const JOB_SCAN: usize = 200;

/// Whose sheet, when it is read, and whether the reader may see devices.
pub(crate) struct Of<'a> {
    pub sid: &'a str,
    /// The session's agent; `None`: nothing on record names it.
    pub agent: Option<&'a str>,
    pub now: i64,
    pub devices: bool,
}

/// The receipt is a write `of` made. Device records are not: the `jobs` list
/// says how each of those stands.
fn wrote(r: &JournalRec, of: &Of<'_>) -> bool {
    r.meta.session == of.sid
        && of.agent.is_none_or(|a| a == r.meta.agent)
        && r.blob.at("op") != "device"
}

/// The claims a receipt names (a renew or a release) or made.
fn claims_of<'a>(v: &'a View, r: &JournalRec) -> Vec<&'a ClaimRec> {
    let mut nos: BTreeSet<u64> = r.blob.at("claim").as_u64().into_iter().collect();
    if let Some(l) = r.blob.at("claims").as_array() {
        nos.extend(l.iter().filter_map(Value::as_u64));
    }
    nos.extend(v.claims.values().filter(|c| c.rc == r.no).map(|c| c.no));
    nos.iter().filter_map(|n| v.claims.get(n)).collect()
}

fn write_row<S: disc::Store>(core: &Core<S>, v: &View, r: &JournalRec) -> Value
where
    S::Error: std::fmt::Debug,
{
    let claimed = if matches!(r.blob.at("op").as_str(), Some("claim" | "release")) {
        claims_of(v, r)
    } else {
        Vec::new()
    };
    let mut ids: BTreeSet<u64> = r.touched.keys().copied().collect();
    ids.extend(r.blob.at("item").as_u64());
    if let Some(l) = r.blob.at("items").as_array() {
        ids.extend(l.iter().filter_map(Value::as_u64));
    }
    ids.extend(claimed.iter().flat_map(|c| c.items.keys().copied()));
    let notes: Vec<String> = ids
        .iter()
        .filter_map(|i| v.comments.get(i))
        .flatten()
        .filter(|c| c.meta.rc == r.no)
        .map(|c| format!("cm-{}", c.no))
        .collect();
    let mut row = json!({"receipt": format!("rc-{}", r.no), "op": r.blob.at("op"),
        "at": core.local(r.meta.t)});
    if !ids.is_empty() {
        row["ids"] = json!(
            ids.iter()
                .take(ROW_IDS)
                .map(|i| id_str(core, v, *i))
                .collect::<Vec<_>>()
        );
        if ids.len() > ROW_IDS {
            row["ids_more"] = json!(ids.len() - ROW_IDS);
        }
    }
    // the plan it applied, so the session can tell which of its plans landed
    if let Some(p) = r.blob.at("plan").as_str() {
        row["plan"] = json!(p);
    }
    if !claimed.is_empty() {
        row["claims"] = json!(
            claimed
                .iter()
                .map(|c| format!("cl-{}", c.no))
                .collect::<Vec<_>>()
        );
    }
    if !notes.is_empty() {
        row["comments"] = json!(notes);
    }
    row
}

/// A claim the session should know of: live, run out, or given back by
/// someone else. One it released itself is done with and has no row. The
/// number orders the rows: live ones first, then the newest.
fn claim_row<S: disc::Store>(
    core: &Core<S>,
    v: &View,
    c: &ClaimRec,
    of: &Of<'_>,
) -> Option<(u8, Value)>
where
    S::Error: std::fmt::Debug,
{
    let items: Vec<String> = c.items.keys().map(|i| id_str(core, v, *i)).collect();
    let mut row = json!({"claim": format!("cl-{}", c.no), "items": items});
    let rank = if c.live(of.now) {
        row["state"] = json!("live");
        row["until"] = json!(core.local(c.expires_ms));
        0
    } else if !c.released {
        row["state"] = json!("lapsed");
        row["ran_out"] = json!(core.local(c.expires_ms));
        // who holds one of its items now
        let by = c.items.keys().find_map(|i| {
            v.item_claim
                .get(i)
                .filter(|n| **n != c.no)
                .and_then(|n| v.claims.get(n))
                .filter(|n| n.live(of.now))
        });
        if let Some(n) = by {
            row["now_held_by"] = json!(n.holder.session);
        }
        1
    } else {
        let end = c.ended.as_ref().filter(|e| e.meta.session != of.sid)?;
        row["state"] = json!("ended_by_another");
        row["by"] = json!(if end.owner {
            "owner"
        } else {
            end.meta.agent.as_str()
        });
        row["at"] = json!(core.local(end.meta.t));
        2
    };
    Some((rank, row))
}

fn job_rows<S: disc::Store>(core: &Core<S>, v: &View, of: &Of<'_>) -> Vec<Value>
where
    S::Error: std::fmt::Debug,
{
    let Some(agent) = of.agent.filter(|_| of.devices) else {
        return Vec::new();
    };
    jobs_by_view(v, agent, of.now, JOB_SCAN)
        .into_iter()
        .filter(|(_, j)| j.session == of.sid)
        .map(|(no, j)| {
            let state = if j.state == "running" && j.past_limit(of.now) {
                "past_limit"
            } else {
                j.state.as_str()
            };
            let mut row = json!({"job": job_id(no), "device": j.device, "state": state,
                "started": core.local(j.started_ms)});
            if let Some(e) = j.exit {
                row["exit"] = json!(e);
            }
            row
        })
        .collect()
}

/// Keep the first `cap` rows under `key`, and say how many more there are.
fn put(o: &mut Map<String, Value>, key: &str, mut rows: Vec<Value>, total: usize, cap: usize) {
    rows.truncate(cap);
    if total > rows.len() {
        o.insert(format!("{key}_more"), json!(total - rows.len()));
    }
    if !rows.is_empty() {
        o.insert(key.to_owned(), Value::Array(rows));
    }
}

/// `writes` (always there, so "nothing" is said), `claims`, `jobs` and
/// `plans` of one session.
pub(crate) fn sheet<S: disc::Store>(
    core: &Core<S>,
    v: &View,
    of: &Of<'_>,
    caps: Caps,
) -> Map<String, Value>
where
    S::Error: std::fmt::Debug,
{
    let mut o = Map::new();

    let mine: Vec<&JournalRec> = v.journal.values().rev().filter(|r| wrote(r, of)).collect();
    let rows = mine
        .iter()
        .take(caps.writes)
        .map(|r| write_row(core, v, r))
        .collect();
    o.insert("writes".into(), json!([]));
    put(&mut o, "writes", rows, mine.len(), caps.writes);

    let mut claims: Vec<(u8, Value)> = v
        .claims
        .values()
        .rev()
        .filter(|c| c.holder.session == of.sid && of.agent.is_none_or(|a| a == c.holder.agent))
        .filter_map(|c| claim_row(core, v, c, of))
        .collect();
    claims.sort_by_key(|(rank, _)| *rank);
    let total = claims.len();
    let rows = claims.into_iter().map(|(_, r)| r).collect();
    put(&mut o, "claims", rows, total, caps.claims);

    let jobs = job_rows(core, v, of);
    let total = jobs.len();
    put(&mut o, "jobs", jobs, total, caps.jobs);

    // Plans are kept in memory only: a restart leaves no trace of one, so the
    // sheet says what follows instead of guessing which were lost.
    o.insert(
        "plans".into(),
        json!(format!(
            "a plan you did not apply is not kept: it is gone after {} minutes or a restart, so plan again",
            PLAN_TTL_MS / 60_000
        )),
    );
    o
}

/// The fields that say which session it is.
fn about<S: disc::Store>(core: &Core<S>, s: &Session) -> Map<String, Value>
where
    S::Error: std::fmt::Debug,
{
    let mut o = json!({"agent": s.agent, "door": s.door.as_str(),
        "started": core.local(s.created_ms), "last_call": core.local(s.last_call_ms),
        // self-reported, never checked
        "model_claimed": s.model,
        "order": s.work.map(|n| format!("CP-{n}")), "parent": s.parent, "focus": s.focus});
    let mut m = o.as_object_mut().map(std::mem::take).unwrap_or_default();
    m.retain(|_, v| !v.is_null());
    m
}

/// The fields of `get @session/<handle>`; `id` is the whole id asked for,
/// and `@session` alone is the caller's own. `None`: not found.
pub(crate) fn registry<S: disc::Store>(
    core: &Core<S>,
    id: &str,
    who: &Ident,
    max_bytes: usize,
) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let sid = match id.strip_prefix("@session/") {
        Some(s) => s.trim(),
        // the call runs as the session it passed, when it passed a good one
        None => match who.actor.as_ref().map(|a| a.session.as_str()) {
            Some(s) if parse_handle(s).is_some() => s,
            _ => {
                return Some(json!({"note":
                    "name a session: get @session/<handle>, or pass yours; get @sessions lists them"}));
            }
        },
    };
    parse_handle(sid)?;
    let session = core.sextant.as_ref().and_then(|sx| sx.session(sid));
    let devices = who.devices_grant().has(Devices::Shell);
    core.store.read(|v, now| -> Option<Value> {
        // a session the store has dropped is still named by what it wrote
        let agent = session.as_ref().map(|s| s.agent.clone()).or_else(|| {
            let wrote = v.journal.values().rev().find(|r| r.meta.session == sid);
            wrote.map(|r| r.meta.agent.clone()).or_else(|| {
                let held = v.claims.values().rev().find(|c| c.holder.session == sid);
                held.map(|c| c.holder.agent.clone())
            })
        })?;
        let of = Of {
            sid,
            agent: Some(&agent),
            now,
            devices,
        };
        let head = match &session {
            Some(s) => about(core, s),
            None => Map::from_iter([("agent".to_owned(), json!(agent))]),
        };
        let mut out = Value::Null;
        for caps in SHEET {
            let mut o = head.clone();
            o.insert("session".into(), json!(sid));
            o.extend(sheet(core, v, &of, caps));
            out = Value::Object(o);
            if out.to_string().len() <= max_bytes {
                break;
            }
        }
        Some(out)
    })
}
