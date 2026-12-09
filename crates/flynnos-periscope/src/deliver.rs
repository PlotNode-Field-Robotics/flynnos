//! Sending the ledger outbox (see [`crate::ledger`]) through the door.
//!
//! The door is a child process speaking MCP on its stdio, normally `ssh` to
//! this machine's own sshd with a key whose forced command is `flynnos-mcp
//! --data … --agent periscope`. So PERISCOPE opens no listener (RL-57), it
//! never touches the store itself, and every write goes through the normal
//! write path stamped with its own agent name. It sends only `brief` (for a
//! session), `get`, `comment`, and a `plan` of `link` ops with its `apply`.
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
pub fn load_outbox(cfg: &Config) -> Outbox {
    read_state_text(&cfg.outbox_file())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| Outbox::from_json(&v))
        .unwrap_or_default()
}

pub fn save_outbox(cfg: &Config, o: &Outbox) -> std::io::Result<()> {
    let mut text = o.to_json().to_string();
    text.push('\n');
    write_atomic(&cfg.outbox_file(), text.as_bytes())
}

/// Queue the writes this poll calls for. Nothing when `[ledger]` is off.
/// Returns how many were queued.
pub fn queue(cfg: &Config, p: &Periscope, new: &[Event]) -> usize {
    let Some(l) = &cfg.ledger else {
        return 0;
    };
    let mut o = load_outbox(cfg);
    let before = o.pending().count();
    for (key, w) in writes_for(p, new, l.events_ticket.as_deref()) {
        if let Some(dropped) = o.offer(key, w) {
            eprintln!("periscope: ledger queue full, dropped {dropped}");
        }
    }
    let queued = o.pending().count().saturating_sub(before);
    if queued > 0
        && let Err(e) = save_outbox(cfg, &o)
    {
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

/// Send one write.
pub fn send_one(door: &mut dyn Door, session: Option<&str>, p: &Pending) -> Outcome {
    let mut call = |tool: &str, args: Value| door.call(tool, with_session(args, session));
    match &p.write {
        Write::Link { ticket, repo, pr } => {
            let r = match call("get", calls::read_ticket(ticket)) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            if r.is_error || !calls::found(&r.body) {
                return Outcome::Refused {
                    gone: !r.is_error || calls::gone(&r.body),
                };
            }
            if calls::already_linked(&r.body, &Write::gh_ref(repo, *pr)) {
                return Outcome::Done;
            }
            let plan = match call("plan", calls::plan_link(ticket, repo, *pr)) {
                Ok(r) => r,
                Err(_) => return Outcome::Unreachable,
            };
            let Some(id) = plan.body["plan_id"].as_str().filter(|_| !plan.is_error) else {
                return Outcome::Refused {
                    gone: calls::gone(&plan.body),
                };
            };
            match call("apply", calls::apply(id, &p.key)) {
                Ok(r) if !r.is_error => Outcome::Done,
                Ok(r) => Outcome::Refused {
                    gone: calls::gone(&r.body),
                },
                Err(_) => Outcome::Unreachable,
            }
        }
        Write::Comment { ticket, body } => {
            match call("comment", calls::comment(ticket, body, &p.key)) {
                Ok(r) if !r.is_error => Outcome::Done,
                Ok(r) => Outcome::Refused {
                    gone: calls::gone(&r.body),
                },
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
    pub dropped: usize,
    pub unreachable: bool,
}

/// Send one batch of `o` through `door`: a `brief` first for a session
/// (writes carry it), then each write in order; stop at the first door
/// failure.
pub fn deliver(door: &mut dyn Door, o: &mut Outbox) -> Sent {
    let mut sent = Sent::default();
    let session = match door.call("brief", json!({"budget": 500})) {
        Ok(r) => r.body["session"].as_str().map(str::to_string),
        Err(_) => {
            sent.unreachable = true;
            return sent;
        }
    };
    for p in o.batch() {
        let outcome = send_one(door, session.as_deref(), &p);
        if o.settle(&p.key, &outcome) {
            sent.dropped += 1;
            eprintln!("periscope: ledger refused {} for good, dropped", p.key);
        }
        match outcome {
            Outcome::Done => sent.done += 1,
            Outcome::Refused { .. } => sent.refused += 1,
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
pub fn turn(cfg: &Config) {
    let Some(l) = &cfg.ledger else {
        return;
    };
    let mut o = load_outbox(cfg);
    if o.pending().next().is_none() {
        return;
    }
    let sent = match LineRpc::spawn(&l.door, DOOR_TIMEOUT) {
        Ok(mut door) => deliver(&mut door, &mut o),
        Err(_) => Sent {
            unreachable: true,
            ..Sent::default()
        },
    };
    if let Err(e) = save_outbox(cfg, &o) {
        eprintln!("periscope: cannot save outbox.json ({:?})", e.kind());
    }
    println!(
        "periscope: ledger done={} refused={} dropped={} waiting={}{}",
        sent.done,
        sent.refused,
        sent.dropped,
        o.pending().count(),
        if sent.unreachable {
            " (door unreachable, retry next turn)"
        } else {
            ""
        }
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{MAX_TRIES, Outbox};
    use flynnos_copy::door::{DoorError, Reply};

    /// A fake ledger: tickets FT-1 (already references example/app#1) and
    /// FT-2; records every call; `down` makes every call fail.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Value)>,
        down: bool,
        refuse_comments: bool,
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
            match tool {
                "brief" => ok(json!({"session": "s-1-test"})),
                "get" => match args["ids"][0].as_str() {
                    Some("FT-1") => ok(json!({"items": [{"id": "FT-1", "links": [
                        {"type": "references", "to": "gh:example/app#1"}]}]})),
                    Some("FT-2") => ok(json!({"items": [{"id": "FT-2", "links": []}]})),
                    _ => err("not_found"),
                },
                "plan" => ok(json!({"plan_id": "pl-1"})),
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
        o.offer("l1".into(), link("FT-1", 1));
        o.offer("l2".into(), link("FT-2", 1));
        o.offer("l9".into(), link("FT-9", 1));
        o.offer(
            "c2".into(),
            Write::Comment {
                ticket: "FT-2".into(),
                body: "PR example/app#1 merged".into(),
            },
        );
        let mut d = Fake::default();
        let sent = deliver(&mut d, &mut o);
        assert_eq!(
            sent,
            Sent {
                done: 3,
                refused: 1,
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
        o.offer("l2".into(), link("FT-2", 1));
        assert_eq!(o.pending().count(), 0);
    }

    #[test]
    fn a_door_that_is_down_keeps_everything_queued() {
        let mut o = Outbox::default();
        o.offer("l2".into(), link("FT-2", 1));
        let mut d = Fake {
            down: true,
            ..Fake::default()
        };
        let sent = deliver(&mut d, &mut o);
        assert!(sent.unreachable);
        assert_eq!(o.pending().count(), 1);
        assert_eq!(o.pending().next().unwrap().tries, 0);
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
        );
        let mut d = Fake {
            refuse_comments: true,
            ..Fake::default()
        };
        for turn in 1..=MAX_TRIES {
            let sent = deliver(&mut d, &mut o);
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
                    merged_ms: None,
                    refs: vec!["FT-3".into()],
                }],
                ..crate::RepoState::default()
            },
        );
        assert_eq!(queue(&cfg, &p, &[]), 0);
        assert!(!cfg.outbox_file().exists());
        cfg.ledger = Some(crate::config::LedgerCfg {
            door: vec!["/bin/false".into()],
            events_ticket: None,
        });
        assert_eq!(queue(&cfg, &p, &[]), 1);
        assert_eq!(queue(&cfg, &p, &[]), 0, "already waiting");
        let o = load_outbox(&cfg);
        assert_eq!(o.pending().next().unwrap().key, "link:FT-3:example/app#4");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
