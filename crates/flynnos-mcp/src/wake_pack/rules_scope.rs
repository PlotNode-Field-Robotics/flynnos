//! The pack's `rules_scope` part (lane 2B): the rules for this job's role and
//! project, each as `id@version` and its first words. The full text arrives at
//! `plan`.
//!
//! The pack's `rules` part carries the safety rules this principal is served,
//! in full. This part never repeats those, and never cuts a safety rule: one
//! the role adds comes here in full.

use super::PackCx;
use super::work::{chain, ticket_of};
use crate::brief::{RULE_SHORT_CHARS, scoped_rules};
use crate::core::{Core, vtok};
use flynnos_items::ids;
use flynnos_items::model::{ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_sextant::rules::{RuleRow, RuleStrength, gather, rules_v};
use serde_json::{Map, Value, json};

/// Rules shown with their first words; the rest are ids only.
const LINES: usize = 12;

/// The rule scopes of a work order's role; `None`: not a role it names.
fn role_scopes(role: &str) -> Option<&'static [&'static str]> {
    match role {
        "pm" => Some(&["all", "pm"]),
        "builder" | "reviewer" => Some(&["all", "code"]),
        "research" => Some(&["all"]),
        _ => None,
    }
}

/// Whether one `applies_to` entry names this ticket. Parts joined by `+` must
/// all match; `op:` and `field:` cannot be judged before a write.
fn entry_matches(entry: &str, t: &ItemState) -> bool {
    entry
        .split('+')
        .all(|part| match part.trim().split_once(':') {
            Some(("kind", k)) => t.kind == k,
            Some(("tag", tag)) => t
                .fields
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|l| l.iter().any(|x| x.as_str() == Some(tag))),
            _ => false,
        })
}

fn applies(rule: &ItemState, ticket: &ItemState) -> bool {
    rule.fields
        .get("applies_to")
        .and_then(Value::as_array)
        .is_some_and(|l| {
            l.iter()
                .filter_map(Value::as_str)
                .any(|e| entry_matches(e, ticket))
        })
}

/// The rule's own item, when the id is one.
fn item_of<'a, S: disc::Store>(core: &Core<S>, v: &'a View, r: &RuleRow) -> Option<&'a ItemState>
where
    S::Error: std::fmt::Debug,
{
    let id = parse_id(&**core.store.schema(), r.id()).ok()?;
    v.items.get(&id)
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let order = cx.order?;
    let agent = cx.who.actor.as_ref().map(|a| a.agent.as_str());
    let role = cx
        .scope
        .role
        .as_deref()
        .or_else(|| order.fields.get("role").and_then(Value::as_str));
    let scopes: Vec<String> = match role.and_then(role_scopes) {
        Some(s) => s.iter().map(|s| (*s).to_owned()).collect(),
        None => core.brief_cfg.scopes_for(agent),
    };
    let ticket = ticket_of(core, cx, order);
    let above: Vec<String> = ticket
        .map(|t| chain(cx.v, t))
        .unwrap_or_default()
        .iter()
        .map(|it| ids::display(it.id))
        .collect();
    let focus = cx.session.focus.as_deref();
    let all = gather(&*core.brief_cfg.rules, cx.v);
    let mine: Vec<RuleRow> = all
        .into_iter()
        .filter(|r| {
            !scoped_rules(vec![r.clone()], &scopes, focus).is_empty()
                || above.iter().any(|a| a == r.scope())
        })
        .collect();
    if mine.is_empty() {
        return None;
    }
    let served = core.rules_for(cx.v, agent, focus);
    let safety: Vec<Value> = mine
        .iter()
        .filter(|r| r.strength() == RuleStrength::Safety)
        .filter(|r| !served.iter().any(|s| s.id() == r.id()))
        .map(RuleRow::to_json)
        .collect();
    let ticket = ticket.and_then(|t| cx.v.items.get(&t));
    let mut rest: Vec<(bool, &RuleRow, Option<&ItemState>)> = mine
        .iter()
        .filter(|r| r.strength() != RuleStrength::Safety)
        .map(|r| {
            let it = item_of(core, cx.v, r);
            let hit = matches!((it, ticket), (Some(i), Some(t)) if applies(i, t));
            (hit, r, it)
        })
        .collect();
    // stable: within each half the block order (strength, id) stays
    rest.sort_by_key(|(hit, ..)| !hit);
    let tag = |r: &RuleRow, it: Option<&ItemState>| match it {
        Some(i) => format!("{}@{}", r.id(), vtok(i.version)),
        None => r.id().to_owned(),
    };
    let rows: Vec<String> = rest
        .iter()
        .take(LINES)
        .map(|(_, r, it)| {
            let mut words: String = r.text().chars().take(RULE_SHORT_CHARS).collect();
            if r.text().chars().count() > RULE_SHORT_CHARS {
                words.push('…');
            }
            format!("{} {words}", tag(r, *it))
        })
        .collect();
    let more: Vec<String> = rest
        .iter()
        .skip(LINES)
        .map(|(_, r, it)| tag(r, *it))
        .collect();
    let mut o = Map::new();
    o.insert("rules_v".into(), json!(rules_v(&mine)));
    if !safety.is_empty() {
        o.insert("safety".into(), Value::Array(safety));
    }
    if !rows.is_empty() {
        o.insert("rows".into(), json!(rows));
    }
    if !more.is_empty() {
        o.insert("more".into(), json!(more.join(" ")));
    }
    Some(Value::Object(o))
}

#[cfg(test)]
mod tests {
    use super::super::work::tests::{core, seed, with_cx};
    use super::*;
    use flynnos_sextant::rules::{OwnerToken, Provenance, RuleSource};
    use std::sync::Arc;

    /// Synthetic rules: a `code` safety rule, many `code` rules, one `pm` rule.
    struct Many;

    impl RuleSource for Many {
        fn rules(&self, _view: &View) -> Vec<RuleRow> {
            let owner = Provenance::Owner(OwnerToken::mint());
            let mk = |id: &str, s, scope: &str| {
                let text = format!("synthetic rule {id} {}", "x".repeat(80));
                RuleRow::from_owner(&owner, id, s, scope, &text, "F-1").expect("a rule")
            };
            let mut out = vec![
                mk("RL-900", RuleStrength::Safety, "code"),
                mk("RL-901", RuleStrength::Must, "pm"),
            ];
            out.extend((910..930).map(|n| mk(&format!("RL-{n}"), RuleStrength::Should, "code")));
            out
        }
    }

    #[test]
    fn a_builder_gets_its_roles_rules_short_and_no_safety_rule_is_cut() {
        let core = core(Arc::new(Many));
        let (_, _, order) = seed(&core, "builder");
        let got = with_cx(&core, Some(&order), |cx| part(&core, cx)).expect("rules");
        // the agent is not served `code` rules, so the role's safety rule is here in full
        assert_eq!(got["safety"][0]["id"], "RL-900", "{got}");
        assert!(got["safety"][0]["text"].as_str().unwrap().len() > 80);
        let rows = got["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), LINES, "{got}");
        assert!(rows[0].as_str().unwrap().ends_with('…'), "{got}");
        // nothing is dropped: the other eight are named
        let more = got["more"].as_str().expect("more");
        assert_eq!(more.split(' ').count(), 8, "{got}");
        assert!(!got.to_string().contains("RL-901"), "{got}");
        assert!(got["rules_v"].as_str().unwrap().starts_with("r-"), "{got}");
    }

    #[test]
    fn a_pm_gets_the_pm_rules_and_not_the_code_ones() {
        let core = core(Arc::new(Many));
        let (_, _, order) = seed(&core, "pm");
        let got = with_cx(&core, Some(&order), |cx| part(&core, cx)).expect("rules");
        assert!(
            got["rows"][0].as_str().unwrap().starts_with("RL-901"),
            "{got}"
        );
        assert!(!got.to_string().contains("RL-910"), "{got}");
    }

    #[test]
    fn a_session_with_no_order_gets_no_rules_scope_part() {
        let core = core(Arc::new(Many));
        seed(&core, "builder");
        assert_eq!(with_cx(&core, None, |cx| part(&core, cx)), None);
    }
}
