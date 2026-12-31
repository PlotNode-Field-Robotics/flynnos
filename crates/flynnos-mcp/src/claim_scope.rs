//! `paths` and `devices` on claims (lane 2H). They go on the claim's receipt
//! as sent, and a new claim is answered with the live claims and open work
//! orders that name the same files or devices. A warning: nothing is refused
//! for an overlap. A claim that sends neither is the claim it always was.

use crate::core::{Core, arg_refused, id_str};
use crate::scope::paths_overlap;
use crate::validate::ArgError;
use flynnos_items::ids::make_id;
use flynnos_items::model::{Actor, ItemState, View};
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};

/// Longest path and device name, as on a work order.
const PATH_CHARS: usize = 200;
const DEVICE_CHARS: usize = 40;
/// Most holders named in one answer, and most path pairs for each.
const HOLDERS: usize = 10;
const PAIRS: usize = 5;

/// The principal of a `claim` (new or renew), with what `args` add to it.
pub(crate) fn dress<S: disc::Store>(
    core: &Core<S>,
    args: &Value,
    mut who: Principal,
) -> Result<Principal, Box<CallToolResult>>
where
    S::Error: std::fmt::Debug,
{
    let mut errs = Vec::new();
    for key in ["paths", "devices"] {
        let Some(list) = args.get(key).and_then(Value::as_array) else {
            continue;
        };
        // a renewal writes no receipt anyone reads these from, so taking them
        // would drop them
        if args.get("renew").is_some() {
            errs.push(bad(
                format!("/{key}"),
                format!("{key} go with ids: a renew keeps what the claim was made with"),
            ));
            continue;
        }
        for (i, x) in list.iter().enumerate() {
            let s = x.as_str().unwrap_or("");
            let problem = if key == "paths" {
                (!path_ok(s)).then(|| {
                    format!(
                        "a path is relative to the repository, at most {PATH_CHARS} characters: an exact path or dir/**, with no .. and no other pattern"
                    )
                })
            } else {
                (!name_ok(s, DEVICE_CHARS))
                    .then(|| format!("a device is a name of at most {DEVICE_CHARS} characters"))
            };
            if let Some(m) = problem {
                errs.push(bad(format!("/{key}/{i}"), m));
            }
        }
        // an empty list says nothing: the call hashes as one without it
        if !list.is_empty() {
            who = who.with_asked(key, json!(list));
        }
    }
    if errs.is_empty() {
        Ok(who)
    } else {
        Err(Box::new(arg_refused(core.def("claim"), &errs)))
    }
}

fn bad(argument: String, message: String) -> ArgError {
    ArgError {
        argument,
        code: "invalid_argument",
        message,
    }
}

fn name_ok(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

/// The rule a work order's paths follow (`flynnos-records`): an exact path, or
/// a folder and everything under it (`dir/**`), relative to the repository.
fn path_ok(p: &str) -> bool {
    let dir = p.strip_suffix("/**").unwrap_or(p);
    name_ok(p, PATH_CHARS)
        && !dir.trim().is_empty()
        && !dir.starts_with(['/', '~'])
        && dir.as_bytes().get(1) != Some(&b':')
        && dir.split('/').all(|part| part != "..")
        && !dir.contains(['*', '?', '[', ']', '{', '}', '\\'])
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect()
}

/// What one claim or order shares with this one, with its words for the line.
/// `None` when they share nothing.
fn shared(
    mine: (&[String], &[String]),
    theirs: (&[String], &[String]),
) -> Option<(Map<String, Value>, String)> {
    let paths = paths_overlap(mine.0, theirs.0);
    let devices: Vec<&String> = mine
        .1
        .iter()
        .filter(|d| {
            theirs
                .1
                .iter()
                .any(|t| t.trim().eq_ignore_ascii_case(d.trim()))
        })
        .collect();
    if paths.is_empty() && devices.is_empty() {
        return None;
    }
    let mut row = Map::new();
    let mut words: Vec<&str> = Vec::new();
    if !paths.is_empty() {
        let shown: Vec<Value> = paths
            .iter()
            .take(PAIRS)
            .map(|(a, b)| json!({"yours": a, "theirs": b}))
            .collect();
        row.insert("paths".into(), json!(shown));
        if paths.len() > PAIRS {
            row.insert("more_paths".into(), json!(paths.len() - PAIRS));
        }
        words.extend(paths.iter().take(PAIRS).map(|(a, _)| a.as_str()));
        words.dedup();
    }
    if !devices.is_empty() {
        row.insert("devices".into(), json!(devices));
        words.extend(devices.iter().map(|d| d.as_str()));
    }
    Some((row, words.join(", ")))
}

/// The ticket of work order `it`, when the order still stands: not returned,
/// closed or expired, and its ticket, if it names one, still open.
fn standing<'a>(v: &View, it: &'a ItemState) -> Option<Option<&'a str>> {
    let state = it.fields.get("state").and_then(Value::as_str);
    if it.kind != "handoff"
        || it.voided
        || it.closed.is_some()
        || !matches!(state, None | Some("open" | "accepted"))
    {
        return None;
    }
    let ticket = it.fields.get("item").and_then(Value::as_str);
    let done = ticket
        .and_then(|t| make_id("FT", t.strip_prefix("FT-")?.parse().ok()?))
        .is_some_and(|id| !v.is_open(id));
    (!done).then_some(ticket)
}

/// After a new claim of `items`: add to the answer's `data`; the returned
/// line, if any, is added to its words.
pub(crate) fn answer<S: disc::Store>(
    core: &Core<S>,
    args: &Value,
    actor: &Actor,
    _items: &[u64],
    data: &mut Value,
) -> Option<String>
where
    S::Error: std::fmt::Debug,
{
    let paths = strings(args.get("paths"));
    let devices = strings(args.get("devices"));
    if paths.is_empty() && devices.is_empty() {
        return None;
    }
    let mine = (paths.as_slice(), devices.as_slice());
    // the order this session works under is its own, not somebody else's
    let own = core
        .sextant
        .as_ref()
        .and_then(|sx| sx.session(&actor.session))
        .and_then(|s| s.work)
        .and_then(|n| make_id("CP", n));
    let found = core.store.read(|v, now| {
        let mut found: Vec<(Map<String, Value>, String)> = Vec::new();
        for c in v.claims.values().filter(|c| {
            c.live(now) && (c.holder.agent != actor.agent || c.holder.session != actor.session)
        }) {
            let blob = v.journal.get(&c.rc).map(|j| &j.blob);
            let theirs = (
                strings(blob.and_then(|b| b.get("paths")).as_ref()),
                strings(blob.and_then(|b| b.get("devices")).as_ref()),
            );
            let Some((mut row, words)) = shared(mine, (&theirs.0, &theirs.1)) else {
                continue;
            };
            let held: Vec<String> = c.items.keys().map(|&i| id_str(core, v, i)).collect();
            let claim = format!("cl-{}", c.no);
            let line = format!("{claim} (session {}): {words}", c.holder.session);
            row.insert("claim".into(), json!(claim));
            row.insert("agent".into(), json!(c.holder.agent));
            row.insert("session".into(), json!(c.holder.session));
            row.insert("items".into(), json!(held));
            found.push((row, line));
        }
        for (&id, it) in v.items.iter().filter(|(id, _)| Some(**id) != own) {
            let Some(ticket) = standing(v, it) else {
                continue;
            };
            let theirs = (
                strings(it.fields.get("paths")),
                strings(it.fields.get("devices")),
            );
            let Some((mut row, words)) = shared(mine, (&theirs.0, &theirs.1)) else {
                continue;
            };
            let order = id_str(core, v, id);
            let line = format!("{order}: {words}");
            row.insert("order".into(), json!(order));
            if let Some(t) = ticket {
                row.insert("item".into(), json!(t));
            }
            if let Some(role) = it.fields.get("role") {
                row.insert("role".into(), role.clone());
            }
            found.push((row, line));
        }
        found
    });
    if found.is_empty() {
        return None;
    }
    let total = found.len();
    let (rows, lines): (Vec<_>, Vec<_>) = found.into_iter().take(HOLDERS).unzip();
    data["overlap"] = json!(rows);
    let mut line = format!(
        "Overlap, a warning only (the claim stands): {}.",
        lines.join("; ")
    );
    if total > HOLDERS {
        data["overlap_more"] = json!(total - HOLDERS);
        line.push_str(&format!(" And {} more.", total - HOLDERS));
    }
    Some(line)
}
