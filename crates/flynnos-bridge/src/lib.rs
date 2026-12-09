//! `flynnos-bridge`: the reconnecting wrapper between a Claude app and its
//! SSH door to FlynnOS (orientation Stage 6, FT-188).
//!
//! A Claude app starts `flynnos-bridge -- ssh … flynnos@arcade` instead of
//! `ssh …`. The bridge speaks MCP stdio (newline-delimited JSON-RPC) to the
//! app and runs ssh underneath. When ssh ends (the Mac slept, the network
//! changed, ARCADE restarted) the bridge:
//!
//! - answers every call that was in flight with a clear "connection dropped,
//!   try again" result, so the app never waits forever;
//! - starts ssh again with backoff (1 s doubling to 30 s), and replays the
//!   app's own `initialize` and `notifications/initialized`, so the app never
//!   sees the restart and needs no relaunch;
//! - while ARCADE is unreachable, answers `brief` with the last signed card
//!   it saw, marked `offline` and `snapshot` with its age, and any other call
//!   with a plain "FlynnOS is not reachable right now" result.
//!
//! The state machine here is pure ([`Bridge::on`]); `main.rs` only moves
//! lines between threads and the child process.

use serde_json::{Value, json};
use std::collections::HashMap;

/// The command's GEM entry: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[(
    "flynnos-bridge",
    "flynnos-bridge [--] COMMAND [ARGS...]",
    "run the app's ssh line and keep it running: reconnect after sleep or a network change, replay the MCP handshake, answer dropped calls with a retry message, and serve the last signed card as an offline snapshot",
)];

/// Backoff bounds between ssh starts, in milliseconds.
pub const BACKOFF_MIN_MS: i64 = 1_000;
pub const BACKOFF_MAX_MS: i64 = 30_000;
/// The id prefix of the bridge's own replayed `initialize`.
pub const REINIT_ID: &str = "flynnos-bridge-reinit";

/// Something that happened.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A line from the app (stdin).
    App(String),
    /// A line from child generation `gen` (its stdout).
    Child(u64, String),
    /// Child generation `gen` ended or could not be started.
    Gone(u64),
    /// Time passes.
    Tick,
}

/// What the bridge wants done.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    ToApp(String),
    /// Write to the current child.
    ToChild(String),
    /// Start child generation `gen`.
    Spawn(u64),
    /// One line for stderr (the app's MCP log).
    Log(String),
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// No child; start one at `next_try`.
    Down {
        since: i64,
        next_try: i64,
    },
    /// A child is starting; our `initialize` (id `reinit`) is out. Lines
    /// from the app wait in `queue`.
    Replaying {
        reinit: String,
    },
    Up,
}

/// One call in flight to the child.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    id: Value,
    tool: Option<String>,
}

pub struct Bridge {
    state: State,
    generation: u64,
    backoff: i64,
    init: Option<Value>,
    initialized: Option<Value>,
    pending: HashMap<String, Pending>,
    queue: Vec<String>,
    /// The last signed card seen in a `brief` result, and when (ms).
    card: Option<(Value, i64)>,
    /// Since when no child has worked (ms); `None` while up.
    down_since: Option<i64>,
}

impl Default for Bridge {
    fn default() -> Self {
        Bridge::new(0)
    }
}

fn tool_of(v: &Value) -> Option<String> {
    (v["method"] == "tools/call")
        .then(|| v["params"]["name"].as_str().map(str::to_string))
        .flatten()
}

/// A tool-call result carrying `text` (`is_error` marks it failed), so the
/// model reads the reason as it reads any tool answer.
fn tool_text(id: &Value, text: &str, structured: Option<Value>, is_error: bool) -> String {
    let mut r = json!({"content": [{"type": "text", "text": text}], "isError": is_error});
    if let Some(s) = structured {
        r["structuredContent"] = s;
    }
    json!({"jsonrpc": "2.0", "id": id, "result": r}).to_string()
}

fn rpc_error(id: &Value, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}}).to_string()
}

impl Bridge {
    /// A bridge that starts its first child at once.
    pub fn new(now: i64) -> Bridge {
        Bridge {
            state: State::Down {
                since: now,
                next_try: now,
            },
            generation: 0,
            backoff: BACKOFF_MIN_MS,
            init: None,
            initialized: None,
            pending: HashMap::new(),
            queue: Vec::new(),
            card: None,
            down_since: Some(now),
        }
    }

    /// The current child generation.
    pub fn current(&self) -> u64 {
        self.generation
    }

    pub fn is_up(&self) -> bool {
        self.state == State::Up
    }

    /// Handle one event at time `now` (ms).
    pub fn on(&mut self, ev: Event, now: i64) -> Vec<Action> {
        let mut out = Vec::new();
        match ev {
            Event::App(line) => self.on_app_line(line, now, &mut out),
            Event::Child(g, line) if g == self.generation => {
                self.on_child_line(line, now, &mut out)
            }
            Event::Child(..) => {}
            Event::Gone(g) if g == self.generation => self.gone(now, &mut out),
            Event::Gone(_) => {}
            Event::Tick => {}
        }
        self.tick(now, &mut out);
        out
    }

    fn tick(&mut self, now: i64, out: &mut Vec<Action>) {
        let State::Down { next_try, .. } = self.state else {
            return;
        };
        if now < next_try {
            return;
        }
        self.generation += 1;
        out.push(Action::Spawn(self.generation));
        match &self.init {
            Some(init) => {
                let reinit = format!("{REINIT_ID}-{}", self.generation);
                let mut req = init.clone();
                req["id"] = json!(reinit);
                out.push(Action::ToChild(req.to_string()));
                self.state = State::Replaying { reinit };
            }
            // the app has not said hello yet: its own initialize goes through
            None => {
                self.state = State::Up;
                self.down_since = None;
            }
        }
    }

    fn on_app_line(&mut self, line: String, now: i64, out: &mut Vec<Action>) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            if self.state == State::Up {
                out.push(Action::ToChild(line));
            }
            return;
        };
        let method = v["method"].as_str().map(str::to_string);
        match method.as_deref() {
            Some("initialize") if self.init.is_none() => self.init = Some(v.clone()),
            Some("notifications/initialized") => self.initialized = Some(v.clone()),
            _ => {}
        }
        let is_request = method.is_some() && v.get("id").is_some_and(|i| !i.is_null());
        match &self.state {
            State::Up => {
                if is_request {
                    self.track(&v);
                }
                out.push(Action::ToChild(line));
            }
            State::Replaying { .. } => self.queue.push(line),
            State::Down { since, .. } => {
                if is_request {
                    out.push(Action::ToApp(self.offline_answer(&v, *since, now)));
                }
                // notifications and the app's answers wait for nobody
            }
        }
    }

    fn track(&mut self, v: &Value) {
        self.pending.insert(
            v["id"].to_string(),
            Pending {
                id: v["id"].clone(),
                tool: tool_of(v),
            },
        );
    }

    fn on_child_line(&mut self, line: String, now: i64, out: &mut Vec<Action>) {
        let v = serde_json::from_str::<Value>(&line).ok();
        if let (State::Replaying { reinit }, Some(v)) = (&self.state, &v)
            && v["id"].as_str() == Some(reinit.as_str())
        {
            // our replayed handshake: swallowed, then the app's notification
            // and whatever it sent meanwhile
            self.state = State::Up;
            self.backoff = BACKOFF_MIN_MS;
            self.down_since = None;
            out.push(Action::Log(format!(
                "flynnos-bridge: reconnected (generation {})",
                self.generation
            )));
            if let Some(n) = &self.initialized {
                out.push(Action::ToChild(n.to_string()));
            }
            for l in std::mem::take(&mut self.queue) {
                self.on_app_line(l, now, out);
            }
            return;
        }
        self.down_since = None;
        if let Some(v) = &v
            && v.get("method").is_none()
            && let Some(p) = self.pending.remove(&v["id"].to_string())
        {
            self.backoff = BACKOFF_MIN_MS;
            if p.tool.as_deref() == Some("brief")
                && let Some(card) = v["result"]["structuredContent"].get("card")
                && card.is_object()
            {
                self.card = Some((card.clone(), now));
            }
        }
        out.push(Action::ToApp(line));
    }

    fn gone(&mut self, now: i64, out: &mut Vec<Action>) {
        let mut dropped: Vec<Pending> = self.pending.drain().map(|(_, p)| p).collect();
        dropped.sort_by_key(|p| p.id.to_string());
        for p in dropped {
            let text = "The connection to FlynnOS dropped while this call was running (the Mac slept or the network changed). The bridge is reconnecting: call it again. A write may or may not have landed: read before you retry it.";
            out.push(Action::ToApp(if p.tool.is_some() {
                tool_text(&p.id, text, None, true)
            } else {
                rpc_error(&p.id, text)
            }));
        }
        // lines queued during a failed replay: answer their requests
        for l in std::mem::take(&mut self.queue) {
            if let Ok(v) = serde_json::from_str::<Value>(&l)
                && v.get("method").is_some()
                && v.get("id").is_some_and(|i| !i.is_null())
            {
                out.push(Action::ToApp(self.offline_answer(&v, now, now)));
            }
        }
        let since = *self.down_since.get_or_insert(now);
        out.push(Action::Log(format!(
            "flynnos-bridge: ssh ended (generation {}); next try in {} s",
            self.generation,
            self.backoff / 1000
        )));
        self.state = State::Down {
            since,
            next_try: now + self.backoff,
        };
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX_MS);
    }

    /// The answer to a request while no child is up.
    fn offline_answer(&self, v: &Value, since: i64, now: i64) -> String {
        let id = &v["id"];
        let down_s = (now - since).max(0) / 1000;
        if tool_of(v).as_deref() == Some("brief")
            && let Some((card, at)) = &self.card
        {
            let age_s = (now - at).max(0) / 1000;
            let text = format!(
                "OFFLINE: FlynnOS (ARCADE) is not reachable (for {down_s} s). This is the last signed card, a snapshot {age_s} s old: treat it as possibly stale, and do not write until brief works again."
            );
            return tool_text(
                id,
                &text,
                Some(json!({"offline": true, "snapshot": true, "age_s": age_s,
                            "down_s": down_s, "card": card})),
                false,
            );
        }
        let text = format!(
            "FlynnOS (ARCADE) is not reachable right now (for {down_s} s): the Mac may have just woken, or ARCADE is off this network. The bridge keeps retrying; try again shortly."
        );
        if tool_of(v).is_some() {
            tool_text(id, &text, None, true)
        } else {
            rpc_error(id, &text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() -> String {
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}).to_string()
    }
    fn note() -> String {
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string()
    }
    fn call(id: u64, tool: &str) -> String {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":{}}})
            .to_string()
    }
    fn reply(id: Value, result: Value) -> String {
        json!({"jsonrpc":"2.0","id":id,"result":result}).to_string()
    }
    fn to_app(a: &[Action]) -> Vec<Value> {
        a.iter()
            .filter_map(|x| match x {
                Action::ToApp(l) => Some(serde_json::from_str(l).unwrap()),
                _ => None,
            })
            .collect()
    }
    fn to_child(a: &[Action]) -> Vec<Value> {
        a.iter()
            .filter_map(|x| match x {
                Action::ToChild(l) => Some(serde_json::from_str(l).unwrap()),
                _ => None,
            })
            .collect()
    }

    /// Start, handshake and one brief that carries a card.
    fn up_with_card() -> Bridge {
        let mut b = Bridge::new(0);
        assert_eq!(b.on(Event::Tick, 0), vec![Action::Spawn(1)]);
        assert!(b.is_up());
        assert_eq!(to_child(&b.on(Event::App(init()), 1)).len(), 1);
        b.on(
            Event::Child(1, reply(json!(0), json!({"serverInfo":{}}))),
            2,
        );
        b.on(Event::App(note()), 3);
        b.on(Event::App(call(1, "brief")), 4);
        let a = b.on(
            Event::Child(
                1,
                reply(
                    json!(1),
                    json!({"structuredContent":{"card":{"sig":"x","marker":"m:5"}}}),
                ),
            ),
            5,
        );
        assert_eq!(to_app(&a)[0]["id"], 1);
        b
    }

    #[test]
    fn a_dropped_call_is_answered_and_the_handshake_is_replayed() {
        let mut b = up_with_card();
        b.on(Event::App(call(2, "find")), 10);
        let a = b.on(Event::Gone(1), 1_000);
        let ans = to_app(&a);
        assert_eq!(ans.len(), 1);
        assert_eq!(ans[0]["id"], 2);
        assert_eq!(ans[0]["result"]["isError"], true);
        assert!(
            ans[0]["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("call it again")
        );
        // nothing before the backoff
        assert!(
            !b.on(Event::Tick, 1_500)
                .iter()
                .any(|x| matches!(x, Action::Spawn(_)))
        );
        let a = b.on(Event::Tick, 2_000);
        assert_eq!(a[0], Action::Spawn(2));
        let c = to_child(&a);
        assert_eq!(c[0]["method"], "initialize");
        assert_eq!(c[0]["id"], format!("{REINIT_ID}-2"));
        // the app keeps talking during the replay: queued
        assert!(to_child(&b.on(Event::App(call(3, "get")), 2_100)).is_empty());
        let a = b.on(
            Event::Child(2, reply(json!(format!("{REINIT_ID}-2")), json!({}))),
            2_200,
        );
        assert!(to_app(&a).is_empty(), "the replayed answer is swallowed");
        let c = to_child(&a);
        assert_eq!(c[0]["method"], "notifications/initialized");
        assert_eq!(c[1]["id"], 3);
        assert!(b.is_up());
        // a stale generation's lines are ignored
        assert!(
            b.on(Event::Child(1, reply(json!(3), json!({}))), 2_300)
                .is_empty()
        );
    }

    #[test]
    fn offline_brief_serves_the_card_as_a_snapshot() {
        let mut b = up_with_card();
        b.on(Event::Gone(1), 10_000);
        let a = b.on(Event::App(call(7, "brief")), 10_500);
        let r = &to_app(&a)[0]["result"];
        assert_eq!(r["isError"], false);
        let s = &r["structuredContent"];
        assert_eq!(s["offline"], true);
        assert_eq!(s["snapshot"], true);
        assert_eq!(s["card"]["marker"], "m:5");
        assert_eq!(s["age_s"], 10);
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("do not write")
        );
        // other calls get a plain retry answer; other methods a JSON-RPC error
        let a = b.on(Event::App(call(8, "plan")), 10_600);
        assert_eq!(to_app(&a)[0]["result"]["isError"], true);
        let ping = json!({"jsonrpc":"2.0","id":9,"method":"ping"}).to_string();
        assert!(to_app(&b.on(Event::App(ping), 10_700))[0]["error"].is_object());
        // notifications while down are dropped quietly
        assert!(to_app(&b.on(Event::App(note()), 10_800)).is_empty());
    }

    #[test]
    fn without_a_card_brief_offline_says_so() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        b.on(Event::Gone(1), 100);
        let r = &to_app(&b.on(Event::App(call(1, "brief")), 200))[0]["result"];
        assert_eq!(r["isError"], true);
        assert!(
            r["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not reachable")
        );
    }

    #[test]
    fn backoff_doubles_to_a_cap_and_resets_when_up() {
        let mut b = Bridge::new(0);
        let mut t = 0;
        b.on(Event::Tick, t);
        let mut waits = Vec::new();
        for _ in 0..7 {
            b.on(Event::Gone(b.current()), t);
            let start = t;
            loop {
                t += 500;
                if b.on(Event::Tick, t)
                    .iter()
                    .any(|x| matches!(x, Action::Spawn(_)))
                {
                    break;
                }
            }
            waits.push(t - start);
        }
        assert_eq!(
            waits,
            vec![1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]
        );
        // an answer from the child resets it
        b.on(Event::App(call(1, "get")), t);
        b.on(Event::Child(b.current(), reply(json!(1), json!({}))), t);
        b.on(Event::Gone(b.current()), t);
        assert!(
            b.on(Event::Tick, t + 1_000)
                .iter()
                .any(|x| matches!(x, Action::Spawn(_)))
        );
    }

    #[test]
    fn a_failed_replay_answers_what_was_queued() {
        let mut b = up_with_card();
        b.on(Event::Gone(1), 0);
        b.on(Event::Tick, 1_000); // replaying generation 2
        b.on(Event::App(call(4, "find")), 1_100);
        let a = b.on(Event::Gone(2), 1_200);
        let ans = to_app(&a);
        assert_eq!(ans.len(), 1);
        assert_eq!(ans[0]["id"], 4);
    }

    #[test]
    fn non_json_lines_pass_through_only_when_up() {
        let mut b = Bridge::new(0);
        b.on(Event::Tick, 0);
        assert_eq!(to_child(&b.on(Event::App("{}".into()), 1)).len(), 1);
        let raw = b.on(Event::App("not json".into()), 2);
        assert_eq!(raw, vec![Action::ToChild("not json".into())]);
        b.on(Event::Gone(1), 3);
        assert!(b.on(Event::App("not json".into()), 4).is_empty());
    }
}
