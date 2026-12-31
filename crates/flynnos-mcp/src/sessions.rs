//! Session plumbing for the tool core: what a call's optional `session`
//! argument means, which actor a write is stamped with, the read log, and the
//! `@sessions` registry.
//!
//! Everything here is a no-op when the core has no sextant
//! ([`Core::with_sextant`]) and for callers that send no `session`, so a
//! caller that does not know about sessions sees the behaviour it always had.

use crate::core::{Core, Ident, vtok};
use crate::tools::ToolDef;
use flynnos_items::model::Actor;
use flynnos_items::plan::parse_id;
use flynnos_sextant::state::parse_handle;
use flynnos_sextant::{Door, FailWhy, Principal, Resolved, Sextant};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The registry behind `get {"ids":["@sessions"]}`.
pub const REGISTRY: &str = "@sessions";

/// The most item ids one read result adds to the read log.
pub const READ_LOG_CAP: usize = 500;

/// The tools whose successful results are written to the read log (`brief`
/// records its own rows, at the versions it read).
const READ_TOOLS: [&str; 3] = ["find", "get", "history"];

/// What a call is, once its `session` argument is resolved.
pub(crate) struct CallCtx {
    /// The caller as the handlers see it: the same identity, except that a
    /// call with a good session carries that session as its actor's session
    /// (so a write's `Meta.session` names it).
    pub who: Ident,
    /// The handle, only when it resolved to one of this agent's sessions.
    pub session: Option<String>,
    /// FT-994: a handle was sent but is not one of this agent's sessions
    /// (`session_unknown` or `session_foreign`); the answer says so.
    pub bad_handle: Option<&'static str>,
}

/// FT-994: say on a successful answer that the `session` sent was not one
/// of the caller's, and which session the call was recorded under, so a
/// typo or a handle kept from before a compaction does not go unseen.
/// FT-1062: a claim made with no session is recorded under the connection's
/// own handle; the answer says so, in the body and not only the footer, and
/// how to avoid it.
pub(crate) fn warn_no_session_claim(r: &mut CallToolResult, recorded: Option<&str>) {
    if r.is_error == Some(true) {
        return;
    }
    let Some(Value::Object(m)) = r.structured_content.as_mut() else {
        return;
    };
    if m.contains_key("session_warning") {
        return;
    }
    m.insert(
        "session_warning".into(),
        json!({
            "code": "no_session",
            "recorded_session": recorded,
            "fix": "this claim is recorded under the connection, not under a session of yours: later writes from your session still pass with the claim token; to claim under your session, call brief and pass the session it gives on every call",
        }),
    );
    let text = Value::Object(m.clone()).to_string();
    r.content = vec![rmcp::model::ContentBlock::text(text)];
}

pub(crate) fn warn_bad_handle(
    r: &mut CallToolResult,
    code: &str,
    sent: &str,
    recorded: Option<&str>,
) {
    if r.is_error == Some(true) {
        return;
    }
    let Some(Value::Object(m)) = r.structured_content.as_mut() else {
        return;
    };
    let sent: String = sent.chars().take(40).collect();
    // FT-1206: a session works only for the connection that called brief
    // (its door and agent name). A subagent or a second door has its own
    // connection, so a handle it was given, or got from another door, is
    // foreign there: it is not a server bug, so say what to do.
    let fix = if code == "session_foreign" {
        "that session was minted for a different connection (another agent name or door, such as a parent agent, a subagent or the other of connector and local tools): a session works only on the connection that called brief. Call brief on THIS connection and pass the session it gives on every call; do not pass a session between agents or doors"
    } else {
        "that session is not known (a typo, or the server restarted): call brief and pass the session it gives on every call"
    };
    m.insert(
        "session_warning".into(),
        json!({
            "code": code,
            "sent": sent,
            "recorded_session": recorded,
            "fix": fix,
        }),
    );
    // the text block mirrors the structured answer
    let text = Value::Object(m.clone()).to_string();
    r.content = vec![rmcp::model::ContentBlock::text(text)];
}

/// Remove the `session` argument from the call's arguments and return it.
/// Handlers never see it, so it cannot change what a retry or a plan hash
/// means.
pub(crate) fn take_handle(args: &mut Value) -> Option<String> {
    args.as_object_mut()?
        .remove("session")
        .and_then(|v| v.as_str().map(str::to_owned))
}

/// Is a call to this tool a write the gate will cover (`plan`, `apply`,
/// `comment`, `claim`)? `apply` with only seen markers or read-only device
/// ops is not.
pub(crate) fn gated<S: disc::Store>(name: &str, args: &Value) -> bool
where
    S::Error: std::fmt::Debug,
{
    match name {
        "plan" | "comment" | "claim" => true,
        "apply" => match args.get("ops") {
            Some(ops) => {
                !(flynnos_tron::Tron::<S>::is_seen_batch(ops)
                    || flynnos_tron::Tron::<S>::is_device_batch(ops))
            }
            None => true,
        },
        _ => false,
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Keep sessions on this core (the daemon opens the store; tests use an
    /// in-memory one).
    pub fn with_sextant(mut self, s: Arc<Sextant>) -> Self {
        self.sextant = Some(s);
        self
    }

    /// How this core's stdio-style clients reached it.
    pub fn with_door(mut self, door: Door) -> Self {
        self.door = door;
        self
    }

    /// The SSH key a hub client signed in with and the key check's outcome.
    pub fn with_key(mut self, key: Option<(Option<String>, crate::keyid::KeyCheck)>) -> Self {
        self.key = key;
        self
    }

    /// The key fingerprint of an SSH caller of this core, when known.
    pub(crate) fn key_fp_for(&self, who: &Ident) -> Option<String> {
        if who.door != Door::Ssh {
            return None;
        }
        self.key.as_ref().and_then(|(fp, _)| fp.clone())
    }

    /// The caller as the sextant sees it.
    pub(crate) fn principal_of(&self, who: &Ident) -> Option<Principal> {
        let agent = who.actor.as_ref()?.agent.clone();
        Some(Principal {
            human: self.cfg.human && flynnos_auth::client::is_human_name(&agent),
            can_write: !self.cfg.read_only && who.missing_scope(true).is_none(),
            agent,
            door: who.door,
            key_fp: self.key_fp_for(who),
        })
    }

    /// The model the actor's session claims (RL-77), if it has a session of
    /// this agent's and said one.
    pub(crate) fn claimed_model(&self, a: &Actor) -> Option<String> {
        let s = self.sextant.as_ref()?.session(&a.session)?;
        (s.agent == a.agent).then_some(s.model).flatten()
    }

    /// RL-77: the first successful write of a session with no model on record
    /// says so, and again only after a brief or a restart. Never a refusal.
    pub(crate) fn warn_no_model(&self, r: &mut CallToolResult, session: &str) {
        if r.is_error == Some(true) {
            return;
        }
        // every write call of a session comes through here, after it ran
        crate::session_card::committed(self, session, r);
        let Some(Value::Object(m)) = r.structured_content.as_mut() else {
            return;
        };
        // a replay or a call that changed nothing keeps the one showing for
        // a write that happens now
        let fresh = m
            .get("mws")
            .is_some_and(|w| w["outcome"] == "applied" && w["replayed"] != true);
        if !fresh {
            return;
        }
        let Some(sx) = self.sextant.as_ref() else {
            return;
        };
        if !sx.tell_no_model(session) {
            return;
        }
        let fix = format!(
            "pass model on brief: brief {{\"mode\":\"session\",\"session\":\"{session}\",\"model\":\"<your model id>\"}}"
        );
        r.content.push(rmcp::model::ContentBlock::text(format!(
            "Warning: RL-77, no model on record: {fix}"
        )));
        m.insert(
            "model_warning".into(),
            json!({"code": "no_model", "rule": "RL-77", "fix": fix}),
        );
    }

    /// Resolve the call's session and decide who it runs as.
    ///
    /// - good handle (this agent's): the call is counted on the session and,
    ///   for the handlers, the actor's session is the handle;
    /// - another agent's handle: treated as no handle, one log line;
    /// - an unknown handle: treated as no handle;
    /// - a gated write by a principal that gets sessions, without a good
    ///   handle: an `f` line, the counter and one log line.
    pub(crate) fn open_call(
        &self,
        def: &ToolDef,
        args: &Value,
        who: &Ident,
        handle: Option<String>,
    ) -> CallCtx {
        let plain = |who: &Ident| CallCtx {
            who: who.clone(),
            session: None,
            bad_handle: None,
        };
        let (Some(sx), Some(actor)) = (self.sextant.as_ref(), who.actor.as_ref()) else {
            return plain(who);
        };
        let resolved = sx.resolve(&actor.agent, handle.as_deref());
        if let Resolved::Ok(s) = resolved {
            sx.touch(&s.id, def.write);
            crate::session_card::note_order(self, &s);
            let mut me = who.clone();
            me.actor = Some(Actor {
                agent: actor.agent.clone(),
                session: s.id.clone(),
            });
            return CallCtx {
                who: me,
                session: Some(s.id),
                bad_handle: None,
            };
        }
        let why = match resolved {
            Resolved::Unknown(_) => FailWhy::UnknownSession,
            Resolved::Foreign(_) => FailWhy::ForeignSession,
            _ => FailWhy::NoSession,
        };
        let bad_handle = match why {
            FailWhy::UnknownSession => Some("session_unknown"),
            FailWhy::ForeignSession => Some("session_foreign"),
            _ => None,
        };
        let instrumented =
            gated::<S>(def.name, args) && self.principal_of(who).is_some_and(|p| p.mints_session());
        if instrumented {
            sx.note_fail(&actor.agent, def.name, why);
        }
        if instrumented || why == FailWhy::ForeignSession {
            self.logs.log(
                "sextant",
                iotower::Level::Warn,
                "write without a usable session",
                &[
                    ("agent", actor.agent.as_str()),
                    ("tool", def.name),
                    ("why", why.as_str()),
                ],
            );
        }
        CallCtx {
            bad_handle,
            ..plain(who)
        }
    }

    /// After a successful `brief`, `find`, `get` or `history` for a call with
    /// a good session: every item id in the result goes to the read log at
    /// the version it has now. Writes add no rows.
    pub(crate) fn log_reads(&self, name: &str, ctx: &CallCtx, r: &CallToolResult) {
        let (Some(sx), Some(handle)) = (self.sextant.as_ref(), ctx.session.as_deref()) else {
            return;
        };
        if !READ_TOOLS.contains(&name) || r.is_error == Some(true) {
            return;
        }
        let Some(sc) = r.structured_content.as_ref() else {
            return;
        };
        if name == "get" {
            self.note_session_loads(handle, sc);
        }
        let mut found = Vec::new();
        collect_ids(sc, &mut found);
        let schema = self.store.schema();
        // each item named, with the versions its rows carry
        let mut wanted: BTreeMap<u64, Vec<&str>> = BTreeMap::new();
        for (id, v) in &found {
            if let Ok(id) = parse_id(&**schema, id) {
                wanted.entry(id).or_default().extend(v.as_deref());
            }
        }
        if wanted.is_empty() {
            return;
        }
        let (items, marker) = self.store.read(|v, _| {
            let items: Vec<(u64, u32)> = wanted
                .iter()
                .filter_map(|(id, seen)| {
                    let it = v.items.get(id)?;
                    // FT-1649: only a get or find row at the current version
                    // reads an item again; a bare mention never does
                    let read = matches!(name, "get" | "find")
                        && seen.iter().any(|s| *s == vtok(it.version));
                    (read || sx.shown_item(handle, *id).is_none()).then_some((*id, it.version))
                })
                .collect();
            (items, v.last_seq)
        });
        sx.record_shown(handle, &items, marker);
    }

    /// `get @sessions`: the live sessions and the counters (`@sessions/all`
    /// adds the idle ones, FT-1658). With no
    /// sextant on this core the list is empty and `enabled` is false.
    pub(crate) fn sessions_registry(&self, live_only: bool) -> Value {
        let Some(sx) = self.sextant.as_ref() else {
            return json!({"enabled": false, "sessions": [], "counters": null});
        };
        let mut rows = sx.registry();
        rows.sort_by_key(|(s, _)| parse_handle(&s.id).unwrap_or(u64::MAX));
        // by default only the live ones, the rest as a count (FT-952, FT-1658)
        let idle_hidden = if live_only {
            rows.iter().filter(|(_, st)| st.as_str() != "live").count()
        } else {
            0
        };
        let sessions: Vec<Value> = self.store.read(|v, now| {
            rows.iter()
                .filter(|(_, st)| !live_only || st.as_str() == "live")
                .map(|(s, st)| {
                    let mut row = json!({
                        "id": s.id,
                        "agent": s.agent,
                        "door": s.door.as_str(),
                        "status": st.as_str(),
                        "idle_s": (now - s.last_call_ms).max(0) / 1000,
                        "cursor": s.cursor.map(|m| format!("m:{m}")),
                        "focus": s.focus,
                        "briefs": s.briefs,
                        "writes": s.writes,
                        // self-reported, never checked
                        "model_claimed": s.model,
                    });
                    // FT-952: a key that holds nothing (cursor, focus) is left out
                    if let Some(m) = row.as_object_mut() {
                        m.retain(|_, v| !v.is_null());
                    }
                    crate::session_card::describe(self, v, now, s, &mut row);
                    row
                })
                .collect()
        });
        let c = sx.counters();
        let mut out = json!({
            "enabled": true,
            "sessions": sessions,
            "counters": {
                "minted": c.minted,
                "writes_no_session": c.writes_no_session,
                "gate_warned": c.gate_warned,
                "gate_refused": c.gate_refused,
                "acked": c.acked,
            },
            "degraded": sx.degraded(),
        });
        if live_only {
            out["not_live"] = json!(idle_hidden);
            if idle_hidden > 0 {
                out["not_live_more"] =
                    json!({"tool": "get", "arguments": {"ids": ["@sessions/all"]}});
            }
        }
        out
    }
}

/// Every object's `id` string in `v` (depth first), skipping registries
/// (`@...`), at most [`READ_LOG_CAP`].
fn collect_ids(v: &Value, out: &mut Vec<(String, Option<String>)>) {
    if out.len() >= READ_LOG_CAP {
        return;
    }
    match v {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("id")
                && !s.starts_with('@')
            {
                let v = m.get("v").and_then(Value::as_str);
                out.push((s.clone(), v.map(str::to_owned)));
            }
            for x in m.values() {
                collect_ids(x, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                collect_ids(x, out);
            }
        }
        _ => {}
    }
}
