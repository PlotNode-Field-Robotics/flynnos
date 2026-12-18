//! Sending the ledger outbox (see [`crate::ledger`]) through the door.
//!
//! The door is a child process speaking MCP on its stdio, normally `ssh` to
//! this machine's own sshd with a key whose forced command is `flynnos-mcp
//! --data … --agent periscope --allow-tools brief,get,comment,plan,apply
//! --allow-ops link,update` (a narrow door, FT-452: the server refuses
//! anything else; `update` is for the one move of FT-1123). So PERISCOPE opens no listener (RL-57), it
//! never touches the store itself, and every write goes through the normal
//! write path stamped with its own agent name. It sends only `brief` (for a
//! session), `get`, `comment`, and a `plan` of one `link` or one `update`
//! op (a status move, never a close) with its `apply`.
//!
//! The outbox lives in `state_dir/outbox.json` (mode 0640): new writes are
//! queued right after each poll, and the queue is sent after it, a bounded
//! batch per turn. A door that cannot be reached leaves everything queued
//! for the next turn.

use crate::config::Config;
use crate::ledger::{Outbox, Outcome, Pending, Write, calls, writes_for};
use crate::service::{read_state_text, write_atomic};
use crate::{Event, Periscope};
use flynnos_copy::door::{Door, LineRpc};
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

/// Send one write.
pub fn send_one(door: &mut dyn Door, session: &mut Option<String>, p: &Pending) -> Outcome {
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
        let outcome = send_one(door, session, &p);
        if o.settle(&p.key, &outcome, now_ms) {
            sent.dropped += 1;
            eprintln!("periscope: ledger gave up on {}, dropped", p.key);
        }
        match outcome {
            Outcome::Done => sent.done += 1,
            Outcome::Refused { .. } => sent.refused += 1,
            Outcome::Wait => sent.waiting += 1,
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
pub fn turn(cfg: &Config, session: &mut Option<String>, now_ms: i64) {
    let Some(l) = &cfg.ledger else {
        return;
    };
    let mut o = load_outbox(cfg, now_ms);
    if o.pending().next().is_none() {
        return;
    }
    let sent = match LineRpc::spawn(&l.door, DOOR_TIMEOUT) {
        Ok(mut door) => deliver(&mut door, &mut o, session, now_ms),
        Err(_) => Sent {
            unreachable: true,
            ..Sent::default()
        },
    };
    if let Err(e) = save_outbox(cfg, &o) {
        eprintln!("periscope: cannot save outbox.json ({:?})", e.kind());
    }
    println!(
        "periscope: ledger done={} refused={} on_claimed={} dropped={} waiting={}{}",
        sent.done,
        sent.refused,
        sent.waiting,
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
    use flynnos_copy::door::{DoorError, Reply};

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
        let sent = deliver(&mut d, &mut o, &mut session, 0);
        assert_eq!(
            sent,
            Sent {
                done: 3,
                refused: 1,
                waiting: 0,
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
        let sent = deliver(&mut d, &mut o, &mut None, 0);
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
            deliver(&mut d, &mut o, &mut session, 1_000);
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
        let sent = deliver(&mut d, &mut o, &mut session, MAX_WAIT_MS + 1);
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
        let first = deliver(&mut d, &mut o, &mut session, 1_000);
        assert_eq!(first.waiting, crate::ledger::PER_TURN);
        let second = deliver(&mut d, &mut o, &mut session, 61_000);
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
        let sent = deliver(&mut d, &mut o, &mut None, 0);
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
        let sent = deliver(&mut d, &mut o, &mut session, 0);
        assert!(sent.unreachable);
        assert_eq!(session, None);
        assert_eq!(o.pending().next().unwrap().tries, 0);
        let sent = deliver(&mut d, &mut o, &mut session, 0);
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
            let sent = deliver(&mut d, &mut o, &mut session, 0);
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
                    draft: false,
                    state: "open",
                    updated_ms: 0,
                    created_ms: 0,
                    merged_ms: None,
                    refs: vec!["FT-3".into()],
                    closes: vec![],
                    merge_sha: None,
                    trusted: true,
                }],
                ..crate::RepoState::default()
            },
        );
        assert_eq!(queue(&cfg, &p, &[], 0), 0);
        assert!(!cfg.outbox_file().exists());
        cfg.ledger = Some(crate::config::LedgerCfg {
            door: vec!["/bin/false".into()],
            events_ticket: None,
            deploy_state: None,
        });
        assert_eq!(queue(&cfg, &p, &[], 0), 1);
        assert_eq!(queue(&cfg, &p, &[], 0), 0, "already waiting");
        let o = load_outbox(&cfg, 0);
        assert_eq!(o.pending().next().unwrap().key, "link:FT-3:example/app#4");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
