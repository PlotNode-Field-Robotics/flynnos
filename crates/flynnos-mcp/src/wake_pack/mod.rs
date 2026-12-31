//! The wake pack a session bound to a work order gets from `brief` (lane 2G;
//! one file per part). Not built yet: the new `brief` arguments are refused,
//! and a brief without them is exactly the old one.

mod desk;
mod rules_scope;
mod said;
mod since;
mod waiting;
mod withdrawn;
mod work;
mod yours;

use crate::core::{Core, Ident};
use crate::result::error;
use crate::scope::{Scope, scope_of};
use crate::validate::ArgError;
use flynnos_items::model::{ItemState, View};
use flynnos_sextant::{Resolved, Session};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// What every part is given. `v` is borrowed under the store lock: a part
/// must not read the store again.
pub struct PackCx<'a> {
    pub v: &'a View,
    pub now: i64,
    pub who: &'a Ident,
    pub session: &'a Session,
    pub order: Option<&'a ItemState>,
    pub scope: &'a Scope,
    pub since: Option<u64>,
    pub resumed: bool,
    pub budget: usize,
}

/// The parts that have something to say, by their key in the pack.
fn gather<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Vec<(&'static str, Value)>
where
    S::Error: std::fmt::Debug,
{
    [
        ("work", work::part(core, cx)),
        ("rules_scope", rules_scope::part(core, cx)),
        ("yours", yours::part(core, cx)),
        ("since", since::part(core, cx)),
        ("withdrawn", withdrawn::part(core, cx)),
        ("desk", desk::part(core, cx)),
        ("said", said::part(core, cx)),
        ("waiting_on_flynn", waiting::part(core, cx)),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k, v?)))
    .collect()
}

/// The arguments only a pack answers.
const ARGS: [&str; 3] = ["work", "client_session", "lost_context"];

/// First thing `brief` asks. `Some`: its answer. `None`: the plain brief.
pub(crate) fn try_pack<S: disc::Store>(
    core: &Core<S>,
    args: &Value,
    who: &Ident,
    handle: Option<&str>,
) -> Option<CallToolResult>
where
    S::Error: std::fmt::Debug,
{
    let asked: Vec<ArgError> = ARGS
        .into_iter()
        .filter(|k| args.get(k).is_some())
        .map(|k| ArgError {
            argument: format!("/{k}"),
            code: "not_supported",
            message: format!("{k} is not built yet: leave it out"),
        })
        .collect();
    if asked.is_empty() {
        return None;
    }
    let session =
        who.actor
            .as_ref()
            .and_then(|a| match core.sextant.as_ref()?.resolve(&a.agent, handle) {
                Resolved::Ok(s) => Some(s),
                _ => None,
            });
    if let (Some(sx), Some(session)) = (core.sextant.as_ref(), session) {
        let shown = sx.shown(&session.id);
        // the parts are reached already; 2G puts their answers in the pack
        let _ = core.store.read(|v, now| {
            let scope = scope_of(v, now, &session, &shown);
            let cx = PackCx {
                v,
                now,
                who,
                session: &session,
                order: None,
                scope: &scope,
                since: session.cursor,
                resumed: false,
                budget: core.brief_cfg.budget_default,
            };
            gather(core, &cx)
        });
    }
    Some(error(
        "not_supported",
        "work orders are not built yet: call brief without work, client_session and lost_context",
        json!({"legal_next": [{"tool": "brief", "why": "send it again without work, client_session and lost_context"}]}),
        &asked,
    ))
}
