//! The "read-me" tag is a Portal person's alone (photo to fact, FT-292).
//!
//! "Read this for me" on the Portal item page marks an item's photos and PDFs
//! for Claude. The mark is Flynn's request, so an agent must not be able to
//! plant one on an item. This reads the planned effects, so it holds after
//! `for_each`, `where` and `undo` have expanded, and for every way a tag can
//! arrive: a create or capture, an update or kind change that sets `tags`, a
//! `tag` op. Taking the tag off is open to everyone (an agent clears it when
//! it has read the file). Both write paths (the interim one and the MWS
//! domain) call it.

use crate::principal::{Channel, Principal, Role};
use flynnos_items::plan::{Effect, Planned};
use flynnos_items::schema::{FieldMap, Problem};

pub(crate) fn read_me_tag_problems(who: &Principal, planned: &Planned) -> Vec<Problem> {
    let portal = who.role() == Role::Human && who.channel() == Channel::Web;
    if portal || who.role() == Role::Owner {
        return Vec::new();
    }
    let has = |m: &FieldMap| {
        m.get("tags")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| {
                a.iter()
                    .any(|t| t.as_str() == Some(flynnos_items::READ_ME_TAG))
            })
    };
    let mut out = Vec::new();
    for (i, e) in planned.effects.iter().enumerate() {
        let (bad, fix) = match e {
            Effect::Create { fields, .. } => (has(fields), "use another tag"),
            Effect::Patch { set, .. } | Effect::KindChange { set, .. } => (
                has(set),
                "use tag/untag for tag changes; the read-me tag itself is the Portal's",
            ),
            Effect::Tag { add, .. } => (
                add.iter().any(|t| t == flynnos_items::READ_ME_TAG),
                "use another tag; you may untag read-me once you have read the file",
            ),
            _ => (false, ""),
        };
        if bad {
            let at = planned
                .effect_op
                .get(i)
                .and_then(|n| planned.ops.get(*n))
                .map_or_else(String::new, |o| o.src.clone());
            out.push(
                Problem::new(
                    at,
                    "not_permitted",
                    format!(
                        "the tag {} is added only from the Portal (it is Flynn's request to read a file); this caller is {} on {}",
                        flynnos_items::READ_ME_TAG,
                        who.role().as_str(),
                        who.channel().as_str()
                    ),
                )
                .fix(fix),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned_with(effects: Vec<Effect>) -> Planned {
        Planned {
            ops: Vec::new(),
            reads: Default::default(),
            effects,
            preview: Vec::new(),
            warnings: Vec::new(),
            counts: Default::default(),
            digest: String::new(),
            handles: Default::default(),
            created_kinds: Vec::new(),
            would_assign: Vec::new(),
            effect_op: Vec::new(),
            replanned: Vec::new(),
            owner: false,
        }
    }

    fn tags(t: &str) -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("tags".into(), serde_json::json!([t]));
        m
    }

    fn adding(t: &str) -> Planned {
        planned_with(vec![
            Effect::Create {
                idx: 0,
                kind: "task".into(),
                fields: tags(t),
                parent: None,
                links: Vec::new(),
            },
            Effect::Patch {
                id: 1,
                set: tags(t),
                unset: Vec::new(),
            },
            Effect::Tag {
                id: 1,
                add: vec![t.into()],
                remove: Vec::new(),
            },
        ])
    }

    #[test]
    fn the_read_me_tag_is_a_portal_persons_alone() {
        let p = adding(flynnos_items::READ_ME_TAG);
        for who in [
            Principal::mcp("claude", "s"),
            Principal::human("flynn", "s"),
            Principal::cli("x", "s"),
            Principal::connector("conn:x", "s"),
            Principal::web("a", "s"),
        ] {
            let ps = read_me_tag_problems(&who, &p);
            assert_eq!(ps.len(), 3, "{:?}", who.role());
            assert!(ps.iter().all(|x| x.code == "not_permitted"));
        }
        assert!(read_me_tag_problems(&Principal::web_human("flynn", "s"), &p).is_empty());
        // any other tag is nobody's business here
        assert!(read_me_tag_problems(&Principal::mcp("a", "s"), &adding("garage")).is_empty());
    }

    #[test]
    fn an_agent_may_take_the_tag_off() {
        let p = planned_with(vec![Effect::Tag {
            id: 1,
            add: Vec::new(),
            remove: vec![flynnos_items::READ_ME_TAG.into()],
        }]);
        assert!(read_me_tag_problems(&Principal::mcp("claude", "s"), &p).is_empty());
    }
}
