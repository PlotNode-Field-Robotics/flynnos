//! The Codex's CLU rules (`CDX-n`). A rule only ever says no, and only to a
//! batch that makes a new violation.

use crate::kinds::ARTICLE;
use crate::tags;
use flynnos_tron::clu::{Change, Check, Hop, Mode, Role, Rule, RuleCode, RulePack, Watch, Witness};
use serde_json::Value;

/// CDX-001: a tag that is not on the starter list and not on another article
/// is a new tag, and a new tag needs a reason.
pub const CDX_001: Rule = Rule {
    id: "CDX-001",
    rev: 1,
    says: "A new article tag needs a reason: it is not on the starter list or on any article",
    fix: "use a tag from get @codex/tags, or add \"reason\": \"why\" to the op",
    gem: "rules/CDX-001",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["tags"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(new_tag_needs_reason),
};

fn new_tag_needs_reason(c: &Change<'_>) -> Option<Witness> {
    if c.field != "tags" || c.role == Role::Owner {
        return None;
    }
    if c.reason.is_some_and(|r| !r.trim().is_empty()) {
        return None;
    }
    let new = c
        .value?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .any(|t| !tags::known(c.before, t));
    new.then(|| Witness::at("tags"))
}

/// CDX-002: only the owner pins or unpins an article. Pinned articles are
/// read first by every agent, so an agent cannot give itself that position.
pub const CDX_002: Rule = Rule {
    id: "CDX-002",
    rev: 1,
    says: "Only Flynn pins or unpins an article: pinned articles are his standing instructions",
    fix: "leave `pinned` alone; ask Flynn to pin it from PORTAL",
    gem: "rules/CDX-002",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["pinned"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(only_owner_pins),
};

fn only_owner_pins(c: &Change<'_>) -> Option<Witness> {
    if c.field != "pinned" || c.role == Role::Owner {
        return None;
    }
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|i| i.fields.get("pinned"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let now = c.value.and_then(Value::as_bool).unwrap_or(false);
    (was != now).then(|| Witness::at("pinned"))
}

pub fn pack() -> RulePack {
    RulePack {
        plugin: "codex",
        rules: vec![CDX_001, CDX_002],
    }
}
