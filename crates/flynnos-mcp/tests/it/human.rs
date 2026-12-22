//! The owner as a person through the Mac app (`--human flynn`): writes are
//! stamped `flynn` with role `human`, which is distinct from an agent in the
//! ledger and never the owner. Only the server's own configuration sets it.
//! Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core(human: bool) -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human,
            default_actor: None,
            time_zone: zone,
        },
    )
}

fn as_(agent: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn call(c: &Core<MemStore>, who: &Ident, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), who);
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn roles_in_history(c: &Core<MemStore>) -> Vec<(String, String)> {
    let (h, err) = call(c, &as_("reader"), "history", json!({}));
    assert!(!err, "{h}");
    h.to_string(); // keep the whole answer in the failure text below
    let mut out = Vec::new();
    fn walk(v: &Value, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(m) => {
                if let (Some(a), Some(r)) = (
                    m.get("agent").and_then(Value::as_str),
                    m.get("role").and_then(Value::as_str),
                ) {
                    out.push((a.to_owned(), r.to_owned()));
                }
                m.values().for_each(|x| walk(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    walk(&h, &mut out);
    out
}

#[test]
fn a_human_connection_writes_as_flynn_with_role_human() {
    let c = core(true);
    let (r, err) = call(
        &c,
        &as_("flynn"),
        "apply",
        json!({"ops":[{"op":"capture","subject":"from the mac app"}],"idempotency_key":"k-human-0001"}),
    );
    assert!(!err, "{r}");
    let roles = roles_in_history(&c);
    assert!(
        roles.contains(&("flynn".into(), "human".into())),
        "{roles:?}"
    );
    assert!(
        roles.iter().all(|(_, r)| r != "owner" && r != "agent"),
        "{roles:?}"
    );
}

#[test]
fn an_agent_on_the_same_server_stays_an_agent() {
    let c = core(true);
    let (r, err) = call(
        &c,
        &as_("claude"),
        "apply",
        json!({"ops":[{"op":"capture","subject":"from an agent"}],"idempotency_key":"k-human-0002"}),
    );
    assert!(!err, "{r}");
    let roles = roles_in_history(&c);
    assert!(
        roles.contains(&("claude".into(), "agent".into())),
        "{roles:?}"
    );
}

#[test]
fn the_name_flynn_is_an_agent_unless_the_server_was_configured_human() {
    // a connection that is not configured human cannot become one by name
    let c = core(false);
    let (r, err) = call(
        &c,
        &as_("flynn"),
        "apply",
        json!({"ops":[{"op":"capture","subject":"pretender"}],"idempotency_key":"k-human-0003"}),
    );
    assert!(!err, "{r}");
    let roles = roles_in_history(&c);
    assert!(
        roles.contains(&("flynn".into(), "agent".into())),
        "{roles:?}"
    );
}

#[test]
fn a_human_has_no_owner_power() {
    let c = core(true);
    let flynn = as_("flynn");
    let (p, err) = call(
        &c,
        &flynn,
        "plan",
        json!({"ops":[{"op":"ask","fields":{"subject":"which breaker?","choices":["20A","30A"]}}]}),
    );
    assert!(!err, "{p}");
    let (r, err) = call(
        &c,
        &flynn,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key":"k-human-0004"}),
    );
    assert!(!err, "{r}");
    let id = r["data"]["created_ids"][0].as_str().unwrap().to_owned();
    // answering is the owner's: refused for a human exactly as for an agent
    let (p, err) = call(
        &c,
        &flynn,
        "plan",
        json!({"ops":[{"op":"answer","id":id,"text":"20A"}]}),
    );
    let r = if err {
        p
    } else {
        call(
            &c,
            &flynn,
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key":"k-human-0005"}),
        )
        .0
    };
    assert!(
        r.to_string().contains("not_permitted"),
        "a human must not answer: {r}"
    );
    assert!(r.to_string().contains("human"), "{r}");
}
