//! Sending the ledger outbox (see [`crate::ledger`]) through the door.
//!
//! The door is a child process speaking MCP on its stdio, normally `ssh` to
//! this machine's own sshd with a key whose forced command is `flynnos-mcp
//! --data … --agent periscope --allow-tools brief,find,get,comment,plan,apply
//! --allow-ops link,update,create,reopen --limit
//! create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent
//! --limit reopen:tag=periscope:by=periscope` (a narrow door, FT-452: the server refuses anything
//! else; `update` is for the one move of FT-1123, `create` and `reopen` for
//! the ticket of a scheduled job, FT-1357, limited to that one kind of
//! ticket and to the tickets this agent made). So PERISCOPE
//! opens no listener (RL-57), it never touches the store itself, and every
//! write goes through the normal write path stamped with its own agent name.
//! It sends only `brief` (for a session), `find` (the tickets of scheduled
//! jobs, by their key), `get`, `comment`, and a `plan` of one `link`,
//! `update`, `create` or `reopen` op (a status move, never a close) with its
//! `apply`.
//!
//! The outbox lives in `state_dir/outbox.json` (mode 0640): new writes are
//! queued right after each poll, and the queue is sent after it, a bounded
//! batch per turn. A door that cannot be reached leaves everything queued
//! for the next turn.

use crate::config::Config;
use crate::ledger::{Outbox, Outcome, Pending, Write, calls, writes_for};
use crate::service::{read_state_text, write_atomic};
use crate::{Event, Periscope};
use flynnos_door::{Door, LineRpc};
use serde_json::{Value, json};
use std::time::Duration;

/// How long one door call may take.
pub const DOOR_TIMEOUT: Duration = Duration::from_secs(30);

/// The saved outbox, or an empty one.
pub fn load_outbox(cfg: &Config, now_ms: i64) -> Outbox {
    read_state_text(&cfg.outbox_file())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| Outbox::from_json(&v, now_ms))
        .unwrap_or_default()
}

pub fn save_outbox(cfg: &Config, o: &Outbox) -> std::io::Result<()> {
    let mut text = o.to_json().to_string();
    text.push('\n');
    write_atomic(&cfg.outbox_file(), text.as_bytes())
}

/// Queue the writes this poll calls for. Nothing when `[ledger]` is off.
/// The outbox is saved whenever anything was queued or dropped. Returns
/// how many were queued.
pub fn queue(cfg: &Config, p: &Periscope, new: &[Event], now_ms: i64) -> usize {
    let Some(l) = &cfg.ledger else {
        return 0;
    };
    let mut o = load_outbox(cfg, now_ms);
    let mut queued = 0;
    let mut changed = false;
    for (key, w) in writes_for(p, new, l.events_ticket.as_deref()) {
        let r = o.offer(key, w, now_ms);
        changed |= r.changed();
        queued += usize::from(r.queued);
        if let Some(dropped) = r.dropped {
            eprintln!("periscope: ledger queue full, dropped {dropped}");
        }
    }
    if changed && let Err(e) = save_outbox(cfg, &o) {
        eprintln!("periscope: cannot save outbox.json ({:?})", e.kind());
    }
    queued
}

/// Add `session` to a call's arguments.
fn with_session(mut args: Value, session: Option<&str>) -> Value {
    if let (Some(s), Some(m)) = (session, args.as_object_mut()) {
        m.insert("session".into(), json!(s));
    }
    args
}

/// How a refused reply settles. A gate that wants a fresh `brief`
/// (`orient_required`) drops the session and ends the turn, so the next
/// turn orients first.
fn judge(body: &Value, session: &mut Option<String>) -> Outcome {
    if calls::codes(body).iter().any(|c| c == "orient_required") {
        *session = None;
        return Outcome::Unreachable;
    }
    calls::refused(body)
}

/// A scheduled job's ticket as found.
struct Found {
    id: String,
    version: String,
    open: bool,
}

/// The most pages of one search: the words of the key narrow it to a few
/// tickets, so more means something is wrong.
const FIND_PAGES: usize = 5;

/// The ticket of the job `key`, open ones first, then closed ones (a closed
/// ticket is not "already ticketed": the job may be bad again, FT-1328). The
/// search is by the words of the key (a few tickets, not every body), is
/// paged, and must add up to the total it reports, or nothing is decided: a
/// half-read list could make a second ticket. A search that does not add
/// up waits (`Outcome::Wait`), so the writes behind it still go.
fn locate(
    door: &mut dyn Door,
    session: &mut Option<String>,
    key: &str,
) -> Result<Option<Found>, Outcome> {
    for state in ["open", "closed"] {
        let mut rows: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut total = None;
        for page in 0..FIND_PAGES {
            let args = with_session(
                calls::find_sched(state, key, cursor.as_deref()),
                session.as_deref(),
            );
            let r = match door.call("find", args) {
                Ok(r) => r,
                Err(_) => return Err(Outcome::Unreachable),
            };
            if r.is_error {
                return Err(judge(&r.body, session));
            }
            let (got, next, t) = calls::find_page(&r.body);
            if page == 0 {
                total = t;
            }
            rows.extend(got);
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        // an unfinished or unaccounted search decides nothing: wait, and try
        // again later (never a block for the writes behind it)
        if cursor.is_some() || total.is_none_or(|t| t != rows.len() as u64) {
            return Err(Outcome::Wait);
        }
        if let Some((id, version)) = calls::with_key(&rows, key) {
            return Ok(Some(Found {
                id,
                version,
                open: state == "open",
            }));
        }
    }
    Ok(None)
}

/// Plan, then apply, one op under `key`.
fn write_op(
    door: &mut dyn Door,
    session: &mut Option<String>,
    plan: Value,
    key: &str,
) -> Result<(), Outcome> {
    let plan = match door.call("plan", with_session(plan, session.as_deref())) {
        Ok(r) => r,
        Err(_) => return Err(Outcome::Unreachable),
    };
    let Some(id) = plan.body["plan_id"].as_str().filter(|_| !plan.is_error) else {
        return Err(judge(&plan.body, session));
    };
    match door.call(
        "apply",
        with_session(calls::apply(id, key), session.as_deref()),
    ) {
        Ok(r) if !r.is_error => Ok(()),
        Ok(r) => Err(judge(&r.body, session)),
        Err(_) => Err(Outcome::Unreachable),
    }
}

/// One comment under `key`.
fn comment_on(
    door: &mut dyn Door,
    session: &mut Option<String>,
    ticket: &str,
    body: &str,
    key: &str,
) -> Result<(), Outcome> {
    match door.call(
        "comment",
        with_session(calls::comment(ticket, body, key), session.as_deref()),
    ) {
        Ok(r) if !r.is_error => Ok(()),
        Ok(r) => Err(judge(&r.body, session)),
        Err(_) => Err(Outcome::Unreachable),
    }
}

/// A scheduled job gone bad: its one ticket is made, reopened or commented.
/// A closed ticket that cannot be reopened (voided, gone, or not one the door
/// lets this agent reopen) gets a new ticket in its place, carrying the same
/// key line, so the newest one speaks for the job.
fn sched_bad(
    door: &mut dyn Door,
    session: &mut Option<String>,
    p: &Pending,
    parent: Option<&str>,
) -> Outcome {
    let Write::SchedBad {
        repo,
        workflow,
        bad_in_row,
        since_ms,
        missing,
        url,
    } = &p.write
    else {
        return Outcome::Done;
    };
    let key = crate::ledger::sched_key(repo, workflow);
    let found = match locate(door, session, &key) {
        Ok(f) => f,
        Err(o) => return o,
    };
    let comment = crate::ledger::sched_bad_comment(*bad_in_row, *since_ms, *missing, url);
    let create = |door: &mut dyn Door, session: &mut Option<String>, tag: &str| {
        let subject = crate::ledger::sched_subject(repo, workflow, *missing);
        let body = crate::ledger::sched_body(repo, workflow, *bad_in_row, *since_ms, *missing, url);
        write_op(
            door,
            session,
            calls::plan_create(&subject, &body, parent),
            &format!("{}:{tag}", p.key),
        )
    };
    let done = match found {
        None => create(door, session, "create"),
        Some(f) if f.open => comment_on(door, session, &f.id, &comment, &format!("{}:c", p.key)),
        Some(f) => match write_op(
            door,
            session,
            calls::plan_reopen(&f.id, &f.version),
            &format!("{}:reopen", p.key),
        ) {
            Ok(()) => comment_on(door, session, &f.id, &comment, &format!("{}:c", p.key)),
            Err(Outcome::Refused { gone: true } | Outcome::Blocked) => {
                create(door, session, "create2")
            }
            Err(o) => Err(o),
        },
    };
    done.map_or_else(|o| o, |()| Outcome::Done)
}

/// A scheduled job well again: a comment on its open ticket, if it has one.
fn sched_green(door: &mut dyn Door, session: &mut Option<String>, p: &Pending) -> Outcome {
    let Write::SchedGreen {
        repo,
        workflow,
        rerun,
    } = &p.write
    else {
        return Outcome::Done;
    };
    let key = crate::ledger::sched_key(repo, workflow);
    match locate(door, session, &key) {
        Ok(Some(f)) if f.open => comment_on(
            door,
            session,
            &f.id,
            if *rerun {
                crate::ledger::SCHED_RERUN_COMMENT
            } else {
                crate::ledger::SCHED_GREEN_COMMENT
            },
            &p.key,
        )
        .map_or_else(|o| o, |()| Outcome::Done),
        Ok(_) => Outcome::Done,
        Err(o) => o,
    }
}

/// A scheduled job with no schedule: one comment on its open ticket, if it
/// has one.
fn sched_stopped(door: &mut dyn Door, session: &mut Option<String>, p: &Pending) -> Outcome {
    let Write::SchedStopped {
        repo,
        workflow,
        gone,
    } = &p.write
    else {
        return Outcome::Done;
    };
    let key = crate::ledger::sched_key(repo, workflow);
    match locate(door, session, &key) {
        Ok(Some(f)) if f.open => comment_on(
            door,
            session,
            &f.id,
            if *gone {
                crate::ledger::SCHED_GONE_COMMENT
            } else {
                crate::ledger::SCHED_STOPPED_COMMENT
            },
            &p.key,
        )
        .map_or_else(|o| o, |()| Outcome::Done),
        Ok(_) => Outcome::Done,
        Err(o) => o,
    }
}

/// Send one write. `parent` is the ticket a new scheduled-job ticket goes
/// under (`[ledger] sched_parent`), if any.
pub fn send_one(
    door: &mut dyn Door,
    session: &mut Option<String>,
    p: &Pending,
    parent: Option<&str>,
) -> Outcome {
    let s = session.clone();
    let mut call = |tool: &str, args: Value| door.call(tool, with_session(args, s.as_deref()));
    match &p.write {
        Write::Link { ticket, repo, pr } => {
            let r = match call("get", calls::read_ticket(ticket)) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            if r.is_error {
                return judge(&r.body, session);
            }
            if !calls::found(&r.body) {
                return Outcome::Refused { gone: true };
            }
            if calls::already_linked(&r.body, &Write::gh_ref(repo, *pr)) {
                return Outcome::Done;
            }
            let plan = match call("plan", calls::plan_link(ticket, repo, *pr)) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            let Some(id) = plan.body["plan_id"].as_str().filter(|_| !plan.is_error) else {
                return judge(&plan.body, session);
            };
            match call("apply", calls::apply(id, &p.key)) {
                Ok(r) if !r.is_error => Outcome::Done,
                Ok(r) => judge(&r.body, session),
                Err(_) => Outcome::Unreachable,
            }
        }
        Write::Move { ticket } => {
            let r = match call("get", calls::read_ticket(ticket)) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            if r.is_error {
                return judge(&r.body, session);
            }
            if !calls::found(&r.body) {
                return Outcome::Refused { gone: true };
            }
            let Some(plan_ops) = calls::move_set(&r.body) else {
                return Outcome::Done;
            };
            let plan = match call("plan", plan_ops) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            let Some(id) = plan.body["plan_id"].as_str().filter(|_| !plan.is_error) else {
                return judge(&plan.body, session);
            };
            match call("apply", calls::apply(id, &p.key)) {
                Ok(r) if !r.is_error => Outcome::Done,
                Ok(r) => judge(&r.body, session),
                Err(_) => Outcome::Unreachable,
            }
        }
        Write::SchedBad { .. } => sched_bad(door, session, p, parent),
        Write::SchedGreen { .. } => sched_green(door, session, p),
        Write::SchedStopped { .. } => sched_stopped(door, session, p),
        Write::Comment { ticket, body } => {
            match call("comment", calls::comment(ticket, body, &p.key)) {
                Ok(r) if !r.is_error => Outcome::Done,
                Ok(r) => judge(&r.body, session),
                Err(_) => Outcome::Unreachable,
            }
        }
    }
}

/// What one delivery turn did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sent {
    pub done: usize,
    pub refused: usize,
    pub waiting: usize,
    /// Writes the door does not allow (kept).
    pub blocked: usize,
    pub dropped: usize,
    pub unreachable: bool,
}

/// Send one batch of `o` through `door`, then each write in order; stop
/// at the first door failure. The session is kept between turns: a
/// `brief` mints one only when there is none (writes carry it).
pub fn deliver(
    door: &mut dyn Door,
    o: &mut Outbox,
    session: &mut Option<String>,
    parent: Option<&str>,
    now_ms: i64,
) -> Sent {
    let mut sent = Sent::default();
    if session.is_none() {
        match door.call("brief", json!({"budget": 500})) {
            Ok(r) => *session = r.body["session"].as_str().map(str::to_string),
            Err(_) => {
                sent.unreachable = true;
                return sent;
            }
        }
    }
    for p in o.batch(now_ms) {
        let outcome = send_one(door, session, &p, parent);
        if o.settle(&p.key, &outcome, now_ms) {
            sent.dropped += 1;
            eprintln!("periscope: ledger gave up on {}, dropped", p.key);
        }
        match outcome {
            Outcome::Done => sent.done += 1,
            Outcome::Refused { .. } => sent.refused += 1,
            Outcome::Wait => sent.waiting += 1,
            Outcome::Blocked => sent.blocked += 1,
            Outcome::Unreachable => {
                sent.unreachable = true;
                break;
            }
        }
    }
    sent
}

/// One delivery turn of the service: when `[ledger]` is on and writes are
/// waiting, open the door, send a batch, save the outbox, log one line.
/// `session` is the ledger session, kept across turns.
pub fn turn(cfg: &Config, p: &mut Periscope, session: &mut Option<String>, now_ms: i64) {
    let Some(l) = &cfg.ledger else {
        return;
    };
    let mut o = load_outbox(cfg, now_ms);
    if o.pending().next().is_none() {
        // nothing waits, so nothing is refused
        if p.set_door_refused(None)
            && let Err(e) = crate::service::save_state(cfg, p)
        {
            eprintln!("periscope: cannot save state.json ({:?})", e.kind());
        }
        return;
    }
    let sent = match LineRpc::spawn(&l.door, DOOR_TIMEOUT) {
        Ok(mut door) => deliver(
            &mut door,
            &mut o,
            session,
            l.sched_parent.as_deref(),
            now_ms,
        ),
        Err(_) => Sent {
            unreachable: true,
            ..Sent::default()
        },
    };
    if let Err(e) = save_outbox(cfg, &o) {
        eprintln!("periscope: cannot save outbox.json ({:?})", e.kind());
    }
    // the brief says how many writes the door refuses, so a door that was
    // never widened is seen, not lost in a log
    let (blocked, since) = o.blocked();
    if p.set_door_refused(since.map(|s| (blocked, s)))
        && let Err(e) = crate::service::save_state(cfg, p)
    {
        eprintln!("periscope: cannot save state.json ({:?})", e.kind());
    }
    println!(
        "periscope: ledger done={} refused={} on_claimed={} not_permitted={} dropped={} waiting={}{}",
        sent.done,
        sent.refused,
        sent.waiting,
        blocked,
        sent.dropped,
        o.pending().count(),
        if sent.unreachable {
            " (door unreachable or needs a fresh brief, retry next turn)"
        } else {
            ""
        }
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{MAX_TRIES, MAX_WAIT_MS, Outbox};
    use flynnos_door::{DoorError, Reply};

    /// A fake ledger: FT-1 already references example/app#1; FT-2 is open;
    /// FT-3 is claimed by someone else (its apply is `locked`); FT-4 is
    /// closed (its plan is refused `illegal_state`). Records every call;
    /// `down` makes every call fail.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Value)>,
        down: bool,
        refuse_comments: bool,
        orient: bool,
    }

    fn ok(body: Value) -> Result<Reply, DoorError> {
        Ok(Reply {
            body,
            is_error: false,
        })
    }

    fn err(code: &str) -> Result<Reply, DoorError> {
        Ok(Reply {
            body: json!({"error": {"code": code}}),
            is_error: true,
        })
    }

    impl Door for Fake {
        fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
            if self.down {
                return Err(DoorError::Closed);
            }
            self.calls.push((tool.to_string(), args.clone()));
            if self.orient && tool != "brief" {
                self.orient = false;
                return err("orient_required");
            }
            let from = args["ops"][0]["from"].as_str();
            match tool {
                "brief" => ok(json!({"session": format!("s-{}-test", self.calls.len())})),
                "get" => match args["ids"][0].as_str() {
                    Some("FT-1") => ok(json!({"items": [{"id": "FT-1", "links": [
                        {"type": "references", "to": "gh:example/app#1"}]}]})),
                    Some(id @ ("FT-2" | "FT-3" | "FT-4")) => {
                        ok(json!({"items": [{"id": id, "links": []}]}))
                    }
                    Some("FT-5") => ok(json!({"items": [{"id": "FT-5", "kind": "build",
                        "state": "open", "v": "v:2", "fields": {"status": "doing"}}]})),
                    Some("FT-6") => ok(json!({"items": [{"id": "FT-6", "kind": "build",
                        "state": "closed", "v": "v:9", "fields": {"status": "done"}}]})),
                    _ => err("not_found"),
                },
                "plan" if from == Some("FT-4") => Ok(Reply {
                    body: json!({"error": {"code": "invalid_argument",
                                           "problems": [{"code": "illegal_state"}]}}),
                    is_error: true,
                }),
                "plan" => ok(json!({"plan_id": format!("pl-{}", from.unwrap_or("x"))})),
                "apply" if args["plan_id"] == "pl-FT-3" => err("locked"),
                "apply" => ok(json!({"data": {}})),
                "comment" if self.refuse_comments => err("conflict"),
                "comment" => ok(json!({"data": {}})),
                _ => err("invalid_argument"),
            }
        }
    }

    fn link(t: &str, pr: u64) -> Write {
        Write::Link {
            ticket: t.into(),
            repo: "example/app".into(),
            pr,
        }
    }

    #[test]
    fn links_are_checked_first_and_only_get_plan_apply_comment_are_sent() {
        let mut o = Outbox::default();
        o.offer("l1".into(), link("FT-1", 1), 0);
        o.offer("l2".into(), link("FT-2", 1), 0);
        o.offer("l9".into(), link("FT-9", 1), 0);
        o.offer(
            "c2".into(),
            Write::Comment {
                ticket: "FT-2".into(),
                body: "PR example/app#1 merged".into(),
            },
            0,
        );
        let mut d = Fake::default();
        let mut session = None;
        let sent = deliver(&mut d, &mut o, &mut session, None, 0);
        assert_eq!(
            sent,
            Sent {
                done: 3,
                refused: 1,
                waiting: 0,
                blocked: 0,
                dropped: 1,
                unreachable: false
            }
        );
        assert_eq!(o.pending().count(), 0);
        let tools: Vec<&str> = d.calls.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(
            tools,
            ["brief", "get", "get", "plan", "apply", "get", "comment"],
            "FT-1 already linked: no plan; FT-9 missing: dropped"
        );
        // every call after brief carries the session; writes carry their key
        assert_eq!(session.as_deref(), Some("s-1-test"));
        assert!(d.calls[1..].iter().all(|(_, a)| a["session"] == "s-1-test"));
        let plan = &d.calls[3].1;
        assert_eq!(plan["ops"].as_array().unwrap().len(), 1);
        assert_eq!(plan["ops"][0]["op"], "link");
        assert_eq!(
            d.calls[4].1["idempotency_key"],
            crate::ledger::idempotency_key("l2")
        );
        assert_eq!(d.calls[6].1["id"], "FT-2");
        // nothing ever closes, updates or moves
        for (tool, a) in &d.calls {
            assert!(["brief", "get", "plan", "apply", "comment"].contains(&tool.as_str()));
            for op in a["ops"].as_array().into_iter().flatten() {
                assert_eq!(op["op"], "link");
            }
        }
        // a second turn sends nothing: all done or dropped
        o.offer("l2".into(), link("FT-2", 1), 0);
        assert_eq!(o.pending().count(), 0);
    }

    #[test]
    fn a_move_updates_an_open_ticket_and_leaves_a_closed_one() {
        let mut o = Outbox::default();
        o.offer(
            "m5".into(),
            Write::Move {
                ticket: "FT-5".into(),
            },
            0,
        );
        o.offer(
            "m6".into(),
            Write::Move {
                ticket: "FT-6".into(),
            },
            0,
        );
        o.offer(
            "m9".into(),
            Write::Move {
                ticket: "FT-9".into(),
            },
            0,
        );
        let mut d = Fake::default();
        let sent = deliver(&mut d, &mut o, &mut None, None, 0);
        assert_eq!((sent.done, sent.dropped), (2, 1), "{sent:?}");
        let tools: Vec<&str> = d.calls.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(tools, ["brief", "get", "plan", "apply", "get", "get"]);
        let op = &d.calls[2].1["ops"][0];
        assert_eq!(op["op"], "update");
        assert_eq!(op["set"], json!({"status": "review"}));
        assert_eq!(op["expected_version"], "v:2");
    }

    #[test]
    fn a_claimed_ticket_waits_and_a_closed_one_is_dropped() {
        let mut o = Outbox::default();
        o.offer("l3".into(), link("FT-3", 1), 0);
        o.offer("l4".into(), link("FT-4", 1), 0);
        let mut d = Fake::default();
        let mut session = None;
        for _ in 0..(MAX_TRIES * 2) {
            deliver(&mut d, &mut o, &mut session, None, 1_000);
        }
        // the closed ticket went at its first refusal; the claimed one waits
        // without spending tries
        let left: Vec<&Pending> = o.pending().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].key, "l3");
        assert_eq!(left[0].tries, 0);
        assert!(o.is_done("l4"));
        // one session for every turn
        assert_eq!(d.calls.iter().filter(|(t, _)| t == "brief").count(), 1);
        // a claim that never ends: dropped once it waited too long
        let sent = deliver(&mut d, &mut o, &mut session, None, MAX_WAIT_MS + 1);
        assert_eq!(sent.dropped, 1);
        assert_eq!(o.pending().count(), 0);
    }

    #[test]
    fn a_comment_behind_many_claimed_links_still_goes_out() {
        let mut o = Outbox::default();
        for i in 0..(crate::ledger::PER_TURN + 5) {
            o.offer(format!("l{i}"), link("FT-3", i as u64 + 1), 0);
        }
        o.offer(
            "c2".into(),
            Write::Comment {
                ticket: "FT-2".into(),
                body: "PR example/app#9 merged".into(),
            },
            0,
        );
        let mut d = Fake::default();
        let mut session = None;
        let first = deliver(&mut d, &mut o, &mut session, None, 1_000);
        assert_eq!(first.waiting, crate::ledger::PER_TURN);
        let second = deliver(&mut d, &mut o, &mut session, None, 61_000);
        assert_eq!(second.done, 1, "{second:?}");
        assert!(o.is_done("c2"));
        assert_eq!(o.pending().count(), crate::ledger::PER_TURN + 5);
    }

    #[test]
    fn a_door_that_is_down_keeps_everything_queued() {
        let mut o = Outbox::default();
        o.offer("l2".into(), link("FT-2", 1), 0);
        let mut d = Fake {
            down: true,
            ..Fake::default()
        };
        let sent = deliver(&mut d, &mut o, &mut None, None, 0);
        assert!(sent.unreachable);
        assert_eq!(o.pending().count(), 1);
        assert_eq!(o.pending().next().unwrap().tries, 0);
    }

    #[test]
    fn a_gate_that_wants_a_brief_drops_the_session_and_retries() {
        let mut o = Outbox::default();
        o.offer("l2".into(), link("FT-2", 1), 0);
        let mut d = Fake {
            orient: true,
            ..Fake::default()
        };
        let mut session = Some("s-old".to_string());
        let sent = deliver(&mut d, &mut o, &mut session, None, 0);
        assert!(sent.unreachable);
        assert_eq!(session, None);
        assert_eq!(o.pending().next().unwrap().tries, 0);
        let sent = deliver(&mut d, &mut o, &mut session, None, 0);
        assert_eq!(sent.done, 1);
        assert!(session.is_some());
    }

    #[test]
    fn a_refused_comment_is_retried_then_dropped() {
        let mut o = Outbox::default();
        o.offer(
            "c".into(),
            Write::Comment {
                ticket: "FT-2".into(),
                body: "b".into(),
            },
            0,
        );
        let mut d = Fake {
            refuse_comments: true,
            ..Fake::default()
        };
        let mut session = None;
        for turn in 1..=MAX_TRIES {
            let sent = deliver(&mut d, &mut o, &mut session, None, 0);
            assert_eq!(sent.refused, 1);
            assert_eq!(sent.dropped, usize::from(turn == MAX_TRIES));
        }
        assert_eq!(o.pending().count(), 0);
        assert!(o.is_done("c"));
    }

    #[test]
    fn writes_are_queued_only_with_a_ledger_section() {
        let dir = std::env::temp_dir().join(format!("periscope-outbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::parse(&format!(
            "state_dir = {:?}\ntoken_file = \"/x/token\"\n[repos]\n\"example/app\" = \"core\"\n",
            dir.display().to_string()
        ))
        .unwrap();
        let mut p = Periscope::new(cfg.repos.clone());
        p.state.insert(
            "example/app".into(),
            crate::RepoState {
                open: vec![crate::Pr {
                    number: 4,
                    title: "t".into(),
                    author: String::new(),
                    branch: String::new(),
                    head_sha: None,
                    draft: false,
                    state: "open",
                    updated_ms: 0,
                    created_ms: 0,
                    merged_ms: None,
                    refs: vec!["FT-3".into()],
                    closes: vec![],
                    merge_sha: None,
                    trusted: true,
                    titled: true,
                }],
                ..crate::RepoState::default()
            },
        );
        assert_eq!(queue(&cfg, &p, &[], 0), 0);
        assert!(!cfg.outbox_file().exists());
        cfg.ledger = Some(crate::config::LedgerCfg {
            door: vec!["/bin/false".into()],
            events_ticket: None,
            sched_parent: None,
            deploy_state: None,
        });
        assert_eq!(queue(&cfg, &p, &[], 0), 1);
        assert_eq!(queue(&cfg, &p, &[], 0), 0, "already waiting");
        let o = load_outbox(&cfg, 0);
        assert_eq!(o.pending().next().unwrap().key, "link:FT-3:example/app#4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- scheduled jobs (FT-1357) --------------------------------------

    /// A door that holds the tickets of scheduled jobs: `find` answers by
    /// state, `plan` and `apply` and `comment` just say yes. Records calls.
    #[derive(Default)]
    struct SchedDoor {
        calls: Vec<(String, Value)>,
        open: Vec<Value>,
        closed: Vec<Value>,
        /// What `counts.total` says (the real row count when `None`).
        total: Option<u64>,
        /// Hand the open rows out one at a time, with a cursor.
        paged: bool,
        /// Refuse the `plan` of this op (`*`: any) with this error code.
        refuse: Option<(&'static str, &'static str)>,
    }

    fn row(id: &str, key: &str, v: u32) -> Value {
        json!({"id": id, "v": format!("v:{v}"),
               "body": format!("some text\nperiscope-key: {key}\nmore")})
    }

    impl Door for SchedDoor {
        fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
            self.calls.push((tool.to_string(), args.clone()));
            let body = match tool {
                "find" => {
                    let q = &args["queries"][0];
                    let rows = if q["state"] == "open" {
                        &self.open
                    } else {
                        &self.closed
                    };
                    let (page, next) = if self.paged && q["state"] == "open" {
                        match q["cursor"].as_str() {
                            None => (rows[..1].to_vec(), Some("c1")),
                            Some(_) => (rows[1..].to_vec(), None),
                        }
                    } else {
                        (rows.clone(), None)
                    };
                    let mut r = json!({"rows": page,
                        "counts": {"total": self.total.unwrap_or(rows.len() as u64)}});
                    if let Some(n) = next {
                        r["next_cursor"] = json!(n);
                    }
                    json!({"results": [r]})
                }
                "plan" => {
                    let op = args["ops"][0]["op"].as_str().unwrap_or("");
                    match self.refuse {
                        Some((o, code)) if o == "*" || o == op => {
                            return Ok(Reply {
                                body: json!({"error": {"code": code}}),
                                is_error: true,
                            });
                        }
                        _ => json!({"plan_id": "pl-1"}),
                    }
                }
                _ => json!({"data": {}}),
            };
            Ok(Reply {
                body,
                is_error: false,
            })
        }
    }

    fn bad(workflow: &str) -> Pending {
        Pending {
            key: "sched:example/app:nightly:red@5".into(),
            write: Write::SchedBad {
                repo: "example/app".into(),
                workflow: workflow.into(),
                bad_in_row: 3,
                since_ms: 1_767_000_000_000,
                missing: false,
                url: "https://example.invalid/run/3".into(),
            },
            tries: 0,
            since_ms: 0,
            next_ms: 0,
            blocked_ms: 0,
        }
    }

    fn tools(d: &SchedDoor) -> Vec<&str> {
        d.calls.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn a_job_with_no_ticket_gets_one_made_with_its_key_in_the_body() {
        let mut d = SchedDoor::default();
        let mut s = Some("s-1".to_string());
        assert_eq!(
            send_one(&mut d, &mut s, &bad("nightly"), None),
            Outcome::Done
        );
        // both states are searched (closed ones too), then plan and apply
        assert_eq!(tools(&d), ["find", "find", "plan", "apply"]);
        assert_eq!(d.calls[0].1["queries"][0]["state"], "open");
        assert_eq!(d.calls[1].1["queries"][0]["state"], "closed");
        // found by the words of the key, in bugs only, not by reading every body
        let q = &d.calls[0].1["queries"][0];
        assert_eq!(q["text"], "sched example app nightly");
        assert_eq!(q["kinds"], json!(["bug"]));
        assert_eq!(q["filter"]["tags"], json!(["ci", "periscope"]));
        let op = &d.calls[2].1["ops"][0];
        assert_eq!(op["op"], "create");
        assert_eq!(op["kind"], "bug");
        assert_eq!(op["subject"], "Scheduled job red: app/nightly");
        let body = op["body"].as_str().unwrap();
        assert!(
            body.contains("periscope-key: sched:example/app/nightly"),
            "{body}"
        );
        assert!(body.contains("3 scheduled runs in a row"), "{body}");
        assert_eq!(op["tags"], json!(["ci", "periscope", "github"]));
        // only what the narrow door allows
        for (t, _) in &d.calls {
            assert!(["find", "plan", "apply", "comment", "get"].contains(&t.as_str()));
        }
        assert!(d.calls.iter().all(|(_, a)| a["session"] == "s-1"));
    }

    #[test]
    fn a_job_with_an_open_ticket_gets_a_comment_not_a_second_ticket() {
        let mut d = SchedDoor {
            open: vec![
                row("FT-7", "sched:example/app/other", 1),
                row("FT-9", "sched:example/app/nightly", 4),
            ],
            ..SchedDoor::default()
        };
        let mut s = None;
        assert_eq!(
            send_one(&mut d, &mut s, &bad("nightly"), None),
            Outcome::Done
        );
        assert_eq!(tools(&d), ["find", "comment"]);
        assert_eq!(d.calls[1].1["id"], "FT-9");
        assert!(
            d.calls[1].1["body"]
                .as_str()
                .unwrap()
                .contains("3 bad scheduled runs in a row")
        );
    }

    #[test]
    fn a_closed_ticket_is_reopened_when_the_job_is_bad_again() {
        // FT-1328: a closed ticket must not count as "already ticketed"
        let mut d = SchedDoor {
            closed: vec![
                row("FT-3", "sched:example/app/nightly", 2),
                row("FT-12", "sched:example/app/nightly", 5),
            ],
            ..SchedDoor::default()
        };
        let mut s = None;
        assert_eq!(
            send_one(&mut d, &mut s, &bad("nightly"), None),
            Outcome::Done
        );
        assert_eq!(tools(&d), ["find", "find", "plan", "apply", "comment"]);
        let op = &d.calls[2].1["ops"][0];
        assert_eq!(op["op"], "reopen");
        assert_eq!(op["id"], "FT-12", "the newest ticket of the key");
        assert_eq!(op["expected_version"], "v:5");
        assert_eq!(d.calls[4].1["id"], "FT-12");
        // an open ticket wins over a closed one
        let mut d = SchedDoor {
            open: vec![row("FT-20", "sched:example/app/nightly", 1)],
            closed: vec![row("FT-12", "sched:example/app/nightly", 5)],
            ..SchedDoor::default()
        };
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), None),
            Outcome::Done
        );
        assert_eq!(tools(&d), ["find", "comment"]);
        assert_eq!(d.calls[1].1["id"], "FT-20");
    }

    #[test]
    fn the_key_is_matched_whole_and_other_text_is_never_a_key() {
        let mut d = SchedDoor {
            open: vec![
                // a longer workflow name that starts the same, and prose
                // that merely mentions the key
                row("FT-1", "sched:example/app/nightly-2", 1),
                json!({"id": "FT-2", "v": "v:1",
                       "body": "see periscope-key: sched:example/app/nightly for more"}),
            ],
            ..SchedDoor::default()
        };
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), None),
            Outcome::Done
        );
        assert_eq!(tools(&d), ["find", "find", "plan", "apply"]);
    }

    #[test]
    fn a_search_that_does_not_add_up_decides_nothing() {
        // the total says 2 but one row came: a ticket could be hiding
        let mut d = SchedDoor {
            open: vec![row("FT-1", "sched:example/app/x", 1)],
            total: Some(2),
            ..SchedDoor::default()
        };
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), None),
            Outcome::Wait
        );
        assert!(!tools(&d).contains(&"plan"));
        // paged results are followed to the end, and found on a later page
        let mut d = SchedDoor {
            open: vec![
                row("FT-1", "sched:example/app/x", 1),
                row("FT-2", "sched:example/app/nightly", 1),
            ],
            paged: true,
            ..SchedDoor::default()
        };
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), None),
            Outcome::Done
        );
        assert_eq!(tools(&d), ["find", "find", "comment"]);
        assert_eq!(d.calls[1].1["queries"][0]["cursor"], "c1");
        assert_eq!(d.calls[2].1["id"], "FT-2");
    }

    #[test]
    fn a_job_well_again_comments_on_its_open_ticket_only() {
        let green = Pending {
            key: "sched:example/app:nightly:green@9".into(),
            write: Write::SchedGreen {
                repo: "example/app".into(),
                workflow: "nightly".into(),
                rerun: false,
            },
            tries: 0,
            since_ms: 0,
            next_ms: 0,
            blocked_ms: 0,
        };
        let mut d = SchedDoor {
            open: vec![row("FT-9", "sched:example/app/nightly", 4)],
            ..SchedDoor::default()
        };
        assert_eq!(send_one(&mut d, &mut None, &green, None), Outcome::Done);
        assert_eq!(tools(&d), ["find", "comment"]);
        assert!(
            d.calls[1].1["body"]
                .as_str()
                .unwrap()
                .contains("ran well again")
        );
        // no ticket, or only a closed one: nothing is written
        for closed in [vec![], vec![row("FT-9", "sched:example/app/nightly", 4)]] {
            let mut d = SchedDoor {
                closed,
                ..SchedDoor::default()
            };
            assert_eq!(send_one(&mut d, &mut None, &green, None), Outcome::Done);
            assert_eq!(tools(&d), ["find", "find"]);
        }
    }

    #[test]
    fn a_job_with_no_schedule_comments_once_on_its_open_ticket_and_makes_none() {
        use crate::ledger::{Outbox, writes_for};
        let stop = Pending {
            key: "sched:example/app:nightly:sched_stopped@9".into(),
            write: Write::SchedStopped {
                repo: "example/app".into(),
                workflow: "nightly".into(),
                gone: false,
            },
            tries: 0,
            since_ms: 0,
            next_ms: 0,
            blocked_ms: 0,
        };
        let mut d = SchedDoor {
            open: vec![row("FT-9", "sched:example/app/nightly", 4)],
            ..SchedDoor::default()
        };
        assert_eq!(send_one(&mut d, &mut None, &stop, None), Outcome::Done);
        assert_eq!(tools(&d), ["find", "comment"]);
        assert_eq!(d.calls[1].1["id"], "FT-9");
        let said = d.calls[1].1["body"].as_str().unwrap().to_string();
        assert!(
            said.contains("no longer has a schedule; PERISCOPE stopped watching it"),
            "{said}"
        );
        // deleted, disabled or renamed: its own words, never "no schedule"
        let gone = Pending {
            write: Write::SchedStopped {
                repo: "example/app".into(),
                workflow: "nightly".into(),
                gone: true,
            },
            ..stop.clone()
        };
        let mut d = SchedDoor {
            open: vec![row("FT-9", "sched:example/app/nightly", 4)],
            ..SchedDoor::default()
        };
        assert_eq!(send_one(&mut d, &mut None, &gone, None), Outcome::Done);
        let said = d.calls[1].1["body"].as_str().unwrap().to_string();
        assert!(
            said.contains("No active workflow with this name any more"),
            "{said}"
        );
        assert!(said.contains("renamed"), "{said}");
        assert!(
            said.contains("still scheduled under the new name"),
            "{said}"
        );
        assert!(!said.contains("no longer has a schedule"), "{said}");
        assert!(!said.contains("schedule:"), "{said}");
        // no ticket, or only a closed one: nothing is written, nothing is made
        for closed in [vec![], vec![row("FT-9", "sched:example/app/nightly", 4)]] {
            let mut d = SchedDoor {
                closed,
                ..SchedDoor::default()
            };
            assert_eq!(send_one(&mut d, &mut None, &stop, None), Outcome::Done);
            assert_eq!(tools(&d), ["find", "find"]);
        }
        // the event queues exactly that write, once, and it survives the file
        let mut p = Periscope::new(vec![crate::RepoCfg::new("example/app", "core")]);
        p.state
            .insert("example/app".into(), crate::RepoState::default());
        let e = Event {
            repo: "example/app".into(),
            team: "core".into(),
            at_ms: 5,
            seen_ms: 6,
            kind: crate::EventKind::SchedStopped {
                workflow: "nightly".into(),
                gone: false,
            },
        };
        let w = writes_for(&p, std::slice::from_ref(&e), None);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].0, format!("sched:{}", e.key()));
        let mut o = Outbox::default();
        assert!(o.offer(w[0].0.clone(), w[0].1.clone(), 0).queued);
        assert!(!o.offer(w[0].0.clone(), w[0].1.clone(), 1).queued);
        let back = Outbox::from_json(&serde_json::from_str(&o.to_json().to_string()).unwrap(), 0);
        assert_eq!(back, o);
        assert_eq!(Event::from_json(&e.to_json()), Some(e));
    }

    #[test]
    fn a_bad_scheduled_event_queues_one_write_and_survives_the_outbox_file() {
        use crate::ledger::{Outbox, writes_for};
        let mut p = Periscope::new(vec![crate::RepoCfg::new("example/app", "core")]);
        p.state
            .insert("example/app".into(), crate::RepoState::default());
        let red = Event {
            repo: "example/app".into(),
            team: "core".into(),
            at_ms: 5,
            seen_ms: 6,
            kind: crate::EventKind::SchedRed {
                workflow: "nightly".into(),
                url: "https://example.invalid/run/3".into(),
                bad_in_row: 3,
                since_ms: 1,
                missing: false,
            },
        };
        let green = Event {
            at_ms: 9,
            kind: crate::EventKind::SchedGreen {
                workflow: "nightly".into(),
                run: 0,
                rerun: false,
            },
            ..red.clone()
        };
        let w = writes_for(&p, &[red.clone(), green.clone()], None);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, format!("sched:{}", red.key()));
        let mut o = Outbox::default();
        for (k, x) in w {
            assert!(o.offer(k, x, 0).queued);
        }
        // a second poll's identical events add nothing
        assert!(
            !o.offer(format!("sched:{}", red.key()), bad("nightly").write, 1)
                .queued
        );
        let back = Outbox::from_json(&serde_json::from_str(&o.to_json().to_string()).unwrap(), 0);
        assert_eq!(back, o);
        // the events survive state.json too
        for e in [red, green] {
            assert_eq!(Event::from_json(&e.to_json()), Some(e));
        }
    }

    #[test]
    fn the_key_and_subject_of_a_job_are_plain_whatever_github_calls_it() {
        use crate::ledger::{sched_key, sched_subject};
        let wf = "night\u{202e}ly run/æ\nx";
        let k = sched_key("example/app", wf);
        assert!(k.starts_with("sched:example/app/night"), "{k}");
        assert!(k.bytes().all(|b| (0x20..0x7f).contains(&b)), "{k}");
        assert_eq!(
            sched_key("example/app", "a".repeat(500).as_str()).len(),
            "sched:example/app/".len() + 80
        );
        let long = sched_subject("example/app", &"w".repeat(300), true);
        assert_eq!(long.chars().count(), 80);
        assert!(long.starts_with("Scheduled job missing: app/"), "{long}");
    }

    #[test]
    fn days_are_written_in_utc() {
        assert_eq!(crate::ledger::day_of(0), "1970-01-01");
        assert_eq!(crate::ledger::day_of(951_868_800_000), "2000-03-01");
        assert_eq!(crate::ledger::day_of(1_798_000_000_000 - 1), "2026-12-23");
    }

    #[test]
    fn a_new_ticket_goes_under_the_parent_when_one_is_set() {
        let mut d = SchedDoor::default();
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), Some("FT-1114")),
            Outcome::Done
        );
        assert_eq!(d.calls[2].1["ops"][0]["parent"], "FT-1114");
        // none set, or not a ticket id: no parent field
        for p in [None, Some("x; drop")] {
            let mut d = SchedDoor::default();
            send_one(&mut d, &mut None, &bad("nightly"), p);
            assert!(d.calls[2].1["ops"][0].get("parent").is_none());
        }
    }

    #[test]
    fn a_closed_ticket_that_cannot_be_reopened_gets_a_new_ticket_in_its_place() {
        for code in ["not_found", "voided", "not_permitted"] {
            let mut d = SchedDoor {
                closed: vec![row("FT-12", "sched:example/app/nightly", 5)],
                refuse: Some(("reopen", code)),
                ..SchedDoor::default()
            };
            assert_eq!(
                send_one(&mut d, &mut None, &bad("nightly"), None),
                Outcome::Done,
                "{code}"
            );
            let ops: Vec<&str> = d
                .calls
                .iter()
                .filter(|(t, _)| t == "plan")
                .map(|(_, a)| a["ops"][0]["op"].as_str().unwrap())
                .collect();
            assert_eq!(ops, ["reopen", "create"], "{code}");
            assert_eq!(tools(&d).last(), Some(&"apply"));
        }
        // any other refusal does not make a second ticket
        let mut d = SchedDoor {
            closed: vec![row("FT-12", "sched:example/app/nightly", 5)],
            refuse: Some(("reopen", "invalid_argument")),
            ..SchedDoor::default()
        };
        assert_eq!(
            send_one(&mut d, &mut None, &bad("nightly"), None),
            Outcome::Refused { gone: false }
        );
    }

    #[test]
    fn a_door_that_does_not_allow_a_write_keeps_it_and_the_others_go() {
        // the door refuses `create` as not_permitted: kept, never counted as
        // a try, never dropped, and the comment behind it still goes
        let mut d = SchedDoor {
            refuse: Some(("create", "not_permitted")),
            ..SchedDoor::default()
        };
        let mut o = Outbox::default();
        o.offer("a".into(), bad("nightly").write, 0);
        o.offer(
            "b".into(),
            Write::Comment {
                ticket: "FT-1".into(),
                body: "x".into(),
            },
            0,
        );
        for round in 0..20 {
            let now = 1_000 + round * 2 * crate::ledger::WAIT_RETRY_MS;
            let sent = deliver(&mut d, &mut o, &mut Some("s".into()), None, now);
            assert_eq!(sent.dropped, 0, "round {round}");
            assert!(!sent.unreachable);
        }
        let waiting: Vec<&str> = o.pending().map(|p| p.key.as_str()).collect();
        assert_eq!(waiting, ["a"], "the comment went, the refused write stays");
        let (n, since) = o.blocked();
        assert_eq!(n, 1);
        assert_eq!(since, Some(1_000));
        // the door is widened: it goes through at the next try
        d.refuse = None;
        let sent = deliver(&mut d, &mut o, &mut Some("s".into()), None, 100 * 3_600_000);
        assert_eq!(sent.done, 1);
        assert_eq!(o.blocked(), (0, None));
        // a refused write is only dropped after a month
        let mut o = Outbox::default();
        o.offer("a".into(), bad("nightly").write, 0);
        let mut d = SchedDoor {
            refuse: Some(("create", "not_permitted")),
            ..SchedDoor::default()
        };
        deliver(&mut d, &mut o, &mut Some("s".into()), None, 1_000);
        deliver(
            &mut d,
            &mut o,
            &mut Some("s".into()),
            None,
            crate::ledger::MAX_BLOCKED_MS + 2_000_000,
        );
        assert_eq!(o.pending().count(), 0);
        // and it survives the outbox file
        let mut o = Outbox::default();
        o.offer("a".into(), bad("nightly").write, 0);
        deliver(&mut d, &mut o, &mut Some("s".into()), None, 5);
        let back = Outbox::from_json(&serde_json::from_str(&o.to_json().to_string()).unwrap(), 10);
        assert_eq!(back.blocked(), (1, Some(5)));
    }

    #[test]
    fn a_search_that_does_not_add_up_waits_and_does_not_block_the_others() {
        let mut d = SchedDoor {
            open: vec![row("FT-1", "sched:example/app/x", 1)],
            total: Some(9),
            ..SchedDoor::default()
        };
        let mut o = Outbox::default();
        o.offer("a".into(), bad("nightly").write, 0);
        o.offer(
            "b".into(),
            Write::Comment {
                ticket: "FT-1".into(),
                body: "x".into(),
            },
            0,
        );
        let sent = deliver(&mut d, &mut o, &mut Some("s".into()), None, 0);
        assert!(!sent.unreachable, "it is not a door failure");
        assert_eq!((sent.waiting, sent.done), (1, 1));
        assert_eq!(
            o.pending().map(|p| p.key.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
    }
}
