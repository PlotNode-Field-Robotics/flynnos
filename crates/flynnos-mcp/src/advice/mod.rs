//! Advice on a plan (lane 5A; one file per part). Not built yet: nothing is
//! added to any answer.

mod changed;
mod cites;
mod dead_ends;
mod holders;
mod risk;
mod rules;
mod unticked;

use crate::core::{Core, Ident};
use crate::scope::{Scope, scope_of};
use flynnos_items::model::View;
use flynnos_sextant::Session;
use serde_json::{Map, Value};

/// What every part is given. `v` is borrowed under the store lock: a part
/// must not read the store again.
pub struct AdviceCx<'a> {
    pub v: &'a View,
    pub now: i64,
    pub who: &'a Ident,
    /// The caller's session, when the call has one.
    pub session: Option<&'a Session>,
    /// The ops planned.
    pub ops: &'a Value,
    /// The items the plan reads and writes.
    pub targets: &'a [u64],
    /// Empty without a session.
    pub scope: &'a Scope,
}

/// The parts that have something to say, by their key in the advice block.
fn gather<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Map<String, Value>
where
    S::Error: std::fmt::Debug,
{
    [
        ("rules", rules::part(core, cx)),
        ("changed", changed::part(core, cx)),
        ("held_by", holders::part(core, cx)),
        ("unticked", unticked::part(core, cx)),
        ("dead_ends", dead_ends::part(core, cx)),
        ("risk", risk::part(core, cx)),
        ("cites", cites::part(core, cx)),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k.to_owned(), v?)))
    .collect()
}

/// After a good plan of item ops, before the gate. `_answer` is the plan's
/// answer, for the block once advice is on.
pub(crate) fn for_plan<S: disc::Store>(
    core: &Core<S>,
    who: &Ident,
    session: Option<&str>,
    ops: &Value,
    targets: &[u64],
    _answer: &mut Value,
) where
    S::Error: std::fmt::Debug,
{
    let sx = core.sextant.as_ref();
    let session = sx.zip(session).and_then(|(sx, id)| sx.session(id));
    let shown = sx
        .zip(session.as_ref())
        .map(|(sx, s)| sx.shown(&s.id))
        .unwrap_or_default();
    // the parts are reached already; 5A decides what of them is sent
    let _ = core.store.read(|v, now| {
        let scope = session
            .as_ref()
            .map_or_else(Scope::default, |s| scope_of(v, now, s, &shown));
        let cx = AdviceCx {
            v,
            now,
            who,
            session: session.as_ref(),
            ops,
            targets,
            scope: &scope,
        };
        gather(core, &cx)
    });
}
