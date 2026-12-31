//! The pack's `desk` part (lane 2E): for the lead, one line for each work
//! order it has out, with its state and what it waits for. The lines that need
//! someone come first.
//!
//! needs lane 3B: `now::board` reads the store itself and a part runs under the
//! store's lock, so it cannot be called here. The rows are built from the view
//! with the same `wait_of`. When the board can be built from a `View`, the
//! state, wait and red of a row should come from it.

use super::PackCx;
use crate::core::Core;
use crate::wait::{WaitCx, WaitState, wait_of};
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_sextant::SessionStatus;
use flynnos_tickets::computed::group_of;
use flynnos_tickets::kinds::Group;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The most rows: twelve helpers are about 420 tokens.
const ROWS: usize = 12;

/// The PM parts are for a session whose order has the role `pm`.
pub(super) fn is_pm(cx: &PackCx<'_>) -> bool {
    cx.scope.role.as_deref() == Some("pm")
}

pub(super) fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

/// The first `max` characters of `s` on one line, marked when cut.
pub(super) fn first_words(s: &str, max: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let kept: String = line.chars().take(max).collect();
    format!("{}…", kept.trim_end())
}

fn age(ms: i64) -> String {
    let min = ms.max(0) / 60_000;
    match min {
        0..=89 => format!("{min}m"),
        90..=2879 => format!("{}h", min / 60),
        _ => format!("{}d", min / 1440),
    }
}

/// `claude-sonnet-5-6` reads as `sonnet`; any other name is kept short.
fn family(model: &str) -> String {
    match model.strip_prefix("claude-") {
        Some(rest) => rest.split('-').next().unwrap_or(rest).to_owned(),
        None => first_words(model, 16),
    }
}

struct Row {
    /// 0 needs someone, 1 running, 2 not taken yet.
    rank: u8,
    id: u64,
    text: String,
}

fn row<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>, it: &ItemState, ticket: Option<u64>) -> Row
where
    S::Error: std::fmt::Debug,
{
    let mut text = flynnos_items::ids::display(it.id);
    if let Some(t) = ticket {
        text = format!("{text} {}", flynnos_items::ids::display(t));
    }
    if let Some(role) = field(it, "role") {
        text = format!("{text} {role}");
    }
    if let Some(model) = field(it, "model") {
        text = format!("{text} {}", family(model));
    }
    let state = field(it, "state").unwrap_or("open");
    if state == "returned" {
        let unmet: Vec<String> = it
            .fields
            .get("returned")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|l| l["met"] == false)
            .map(|l| l["n"].to_string())
            .collect();
        let result = field(it, "result").unwrap_or("done");
        let (rank, tail) = if unmet.is_empty() {
            (1, String::new())
        } else {
            (0, format!(", line {} unmet: needs Flynn", unmet.join(",")))
        };
        return Row {
            rank,
            id: it.id,
            text: format!("{text}: returned {result}{tail}"),
        };
    }
    if state != "accepted" {
        return Row {
            rank: 2,
            id: it.id,
            text: format!("{text}: not accepted, {}", age(cx.now - it.created.t)),
        };
    }
    // `None`: no session records here, so nothing is said about being idle
    let (doing, idle) = match core.sextant.as_ref() {
        None => ("accepted".to_owned(), false),
        Some(sx) => match field(it, "accepted_by").and_then(|s| sx.session(s)) {
            None => ("session gone".to_owned(), true),
            Some(s) if sx.status_of(&s) == SessionStatus::Live => ("working".to_owned(), false),
            Some(s) => (format!("idle {}", age(cx.now - s.last_call_ms)), true),
        },
    };
    let wait = ticket.and_then(|t| wait_of(cx.v, &WaitCx::of(core, cx.now), t));
    let active = ticket
        .and_then(|t| cx.v.items.get(&t))
        .is_some_and(|t| t.closed.is_none() && group_of(t) == Some(Group::Active));
    let (wait, red) = match wait {
        Some((w, at, since)) => {
            let note = match at {
                WaitState::Waiting => "",
                WaitState::Met => " MET",
                // the watcher cannot say: never shown as red
                WaitState::Unknown => " (unknown)",
            };
            (
                format!(
                    ", wait {} {}{note} {}",
                    w.on.as_str(),
                    first_words(&w.reff, 20),
                    age(cx.now - since)
                ),
                at == WaitState::Met,
            )
        }
        None if idle && active => (", wait NONE".to_owned(), true),
        None => (String::new(), false),
    };
    let mark = if red { " [red]" } else { "" };
    Row {
        rank: u8::from(!red),
        id: it.id,
        text: format!("{text}: {doing}{wait}{mark}"),
    }
}

/// The work orders this lead has out: those this session issued, and those on
/// a ticket under the lead's own (so a lead that took over sees them too).
fn orders<'a, S: disc::Store>(
    core: &Core<S>,
    v: &'a View,
    cx: &PackCx<'_>,
) -> Vec<(&'a ItemState, Option<u64>)>
where
    S::Error: std::fmt::Debug,
{
    let ticket_of =
        |it: &ItemState| field(it, "item").and_then(|r| parse_id(&**core.store.schema(), r).ok());
    let under: BTreeSet<u64> = cx
        .order
        .and_then(ticket_of)
        .into_iter()
        .flat_map(|t| v.descendants(t))
        .collect();
    let own = cx.order.map(|o| o.id);
    v.items
        .values()
        .filter(|it| it.kind == "handoff" && !it.voided && it.closed.is_none())
        .filter(|it| Some(it.id) != own && field(it, "role") != Some("pm"))
        .filter(|it| !matches!(field(it, "state"), Some("closed" | "expired")))
        .map(|it| (it, ticket_of(it)))
        .filter(|(it, ticket)| {
            field(it, "parent") == Some(cx.session.id.as_str())
                || ticket.is_some_and(|t| under.contains(&t))
        })
        .collect()
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !is_pm(cx) {
        return None;
    }
    let mut rows: Vec<Row> = orders(core, cx.v, cx)
        .into_iter()
        .map(|(it, ticket)| row(core, cx, it, ticket))
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|r| (r.rank, r.id));
    let more = rows.len().saturating_sub(ROWS);
    let lines: Vec<String> = rows.into_iter().take(ROWS).map(|r| r.text).collect();
    let mut out = json!({"rows": lines});
    if more > 0 {
        out["more"] = json!(more);
    }
    Some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::core::Ident;
    use crate::scope::Scope;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_sextant::{Door, MemOpStore, Session, Sextant, SextantConfig};
    use std::sync::Arc;

    pub(crate) type Mem = Core<disc_store_file::MemStore>;

    pub(crate) struct Rig {
        pub core: Mem,
        pub clock: Arc<ManualClock>,
        pub who: Ident,
        pub lead: Session,
        keys: std::cell::Cell<u32>,
    }

    pub(crate) fn rig() -> Rig {
        let zone = flynnos_platform::HomeZone::default();
        let clock = Arc::new(ManualClock::new(1_796_472_000_000));
        let tron = flynnos_tron::Tron::boot(
            disc_store_file::MemStore::new(),
            crate::default_plugins(&zone).unwrap(),
            flynnos_tron::TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let sx = Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap();
        let lead = sx.mint("desk-a", Door::Local, "c");
        let core = Core::new(
            Arc::new(tron),
            crate::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_sextant(Arc::new(sx));
        let who = Ident {
            actor: Some(flynnos_items::model::Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        Rig {
            core,
            clock,
            who,
            lead,
            keys: std::cell::Cell::new(0),
        }
    }

    impl Rig {
        fn call(&self, tool: &str, args: Value) -> Value {
            let r = self.core.call(tool, args.as_object().cloned(), &self.who);
            let out = r.structured_content.clone().unwrap_or(Value::Null);
            assert_ne!(r.is_error, Some(true), "{tool}: {out}");
            out
        }

        /// Plan and apply one op.
        pub fn write(&self, op: Value) {
            self.keys.set(self.keys.get() + 1);
            let plan = self.call("plan", json!({"ops": [op]}));
            let key = format!("k-pack-{:04}", self.keys.get());
            self.call(
                "apply",
                json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
            );
        }

        /// The number of the newest item of `kind`, as its id.
        pub fn newest(&self, kind: &str) -> String {
            self.core.store.read(|v, _| {
                let it = v.items.values().filter(|i| i.kind == kind);
                let last = it.max_by_key(|i| i.created.rc).expect("an item");
                flynnos_items::ids::display(last.id)
            })
        }

        pub fn id(&self, id: &str) -> u64 {
            parse_id(&**self.core.store.schema(), id).unwrap()
        }

        /// Run one part as the lead would get it, over `view`.
        pub fn run(
            &self,
            role: Option<&str>,
            since: Option<u64>,
            order: Option<&str>,
            view: &View,
            part: fn(&Mem, &PackCx<'_>) -> Option<Value>,
        ) -> Option<Value> {
            let scope = Scope {
                role: role.map(str::to_owned),
                ..Scope::default()
            };
            let now = self.core.store.read(|_, now| now);
            let order = order.map(|o| &view.items[&self.id(o)]);
            part(
                &self.core,
                &PackCx {
                    v: view,
                    now,
                    who: &self.who,
                    session: &self.lead,
                    order,
                    scope: &scope,
                    since,
                    resumed: false,
                    budget: 1500,
                },
            )
        }

        pub fn view(&self) -> View {
            self.core.store.read(|v, _| v.clone())
        }

        /// A ticket in `doing` and a work order on it issued by the lead.
        pub fn order(&self, n: usize, extra: Value) -> String {
            self.write(json!({"op":"create","kind":"task",
                "subject": format!("paint fence {n}"), "status":"doing"}));
            let ticket = self.newest("task");
            let mut op = json!({"op":"create","kind":"handoff","item":ticket,
                "role":"builder","model":"claude-sonnet-5-6",
                "objective":format!("paint fence {n}"),"remaining":["prime","paint"],
                "receiver":"any","parent":self.lead.id});
            for (k, val) in extra.as_object().unwrap() {
                op[k] = val.clone();
            }
            self.write(op);
            self.newest("handoff")
        }
    }

    fn rows(out: &Value) -> Vec<String> {
        out["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn only_the_lead_gets_a_desk() {
        let r = rig();
        r.order(1, json!({}));
        let v = r.view();
        assert!(r.run(None, None, None, &v, part).is_none());
        assert!(r.run(Some("builder"), None, None, &v, part).is_none());
        assert!(r.run(Some("pm"), None, None, &v, part).is_some());
    }

    #[test]
    fn twelve_helpers_fit_about_420_tokens() {
        let r = rig();
        let helper = r
            .core
            .sextant
            .as_ref()
            .unwrap()
            .mint("desk-a", Door::Local, "h");
        for n in 0..12 {
            r.order(n, json!({"state":"accepted","accepted_by":helper.id}));
        }
        let out = r.run(Some("pm"), None, None, &r.view(), part).unwrap();
        assert_eq!(rows(&out).len(), 12, "{out}");
        assert!(out.get("more").is_none(), "{out}");
        // four characters to a token
        assert!(
            out.to_string().len() <= 420 * 4,
            "{}",
            out.to_string().len()
        );
        r.order(12, json!({}));
        let out = r.run(Some("pm"), None, None, &r.view(), part).unwrap();
        assert_eq!((rows(&out).len(), &out["more"]), (12, &json!(1)), "{out}");
    }

    #[test]
    fn an_unmet_line_needs_flynn_and_idle_work_with_no_wait_is_red() {
        let r = rig();
        let helper = r
            .core
            .sextant
            .as_ref()
            .unwrap()
            .mint("desk-a", Door::Local, "h");
        let fine = r.order(1, json!({}));
        let idle = r.order(2, json!({"state":"accepted","accepted_by":helper.id}));
        let cut = r.order(
            3,
            json!({"state":"returned","result":"partial","returned":[
                {"n":1,"met":true},{"n":2,"met":false,"why":"no paint left"}]}),
        );
        let out = r.run(Some("pm"), None, None, &r.view(), part).unwrap();
        assert!(
            rows(&out)
                .iter()
                .any(|l| l.starts_with(&idle) && l.ends_with(": working"))
        );
        r.clock.advance(40 * 60_000);
        let out = r.run(Some("pm"), None, None, &r.view(), part).unwrap();
        let lines = rows(&out);
        assert!(lines[0].starts_with(&idle), "{out}");
        assert!(
            lines[0].ends_with("sonnet: idle 40m, wait NONE [red]"),
            "{out}"
        );
        assert!(lines[1].starts_with(&cut), "{out}");
        assert!(
            lines[1].ends_with("returned partial, line 2 unmet: needs Flynn"),
            "{out}"
        );
        assert!(
            lines[2].starts_with(&fine) && lines[2].contains("not accepted"),
            "{out}"
        );
    }

    #[test]
    fn another_sessions_orders_are_not_on_the_desk() {
        let r = rig();
        r.order(1, json!({"parent":"s-99-zzzz"}));
        assert!(r.run(Some("pm"), None, None, &r.view(), part).is_none());
    }
}
