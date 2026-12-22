//! The Codex's CLU rules (`CDX-n`). A rule only ever says no, and only to a
//! batch that makes a new violation.

use crate::kinds::ARTICLE;
use crate::{claim_ids, tags};
use flynnos_items::model::{ATTACHMENT, ItemState};
use flynnos_tron::clu::{
    Change, Check, Hop, ItemId, Look, Mode, Role, Rule, RuleCode, RulePack, Watch, Witness,
};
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

fn is_words(it: &ItemState) -> bool {
    it.kind == ARTICLE && it.fields.get("type").and_then(Value::as_str) == Some("words")
}

/// CDX-016: a pinned article is read as Flynn's standing instructions, so
/// only Flynn rewrites what the brief serves (title, body), retypes it or
/// voids it (FT-1553). An agent's rollback or undo that would change one of
/// these is refused too. Its notes, claims, tags and files stay open.
pub const CDX_016: Rule = Rule {
    id: "CDX-016",
    rev: 1,
    says: "Only Flynn changes the title, body or type of a pinned article, or voids it: pinned articles are his standing instructions",
    fix: "leave it; tell Flynn what should change, and he edits it in PORTAL",
    gem: "rules/CDX-016",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["title", "body", "type", "voided", "kind"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(pinned_text_is_flynns),
};

fn pinned_text_is_flynns(c: &Change<'_>) -> Option<Witness> {
    if c.role == Role::Owner || c.writer_is_flynn {
        return None;
    }
    let before = c.before.items.get(&c.item)?;
    if before.fields.get("pinned").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    // voiding, unvoiding and a kind change carry no value: always a change
    let changes = match c.field {
        "title" | "body" | "type" => c.value != before.fields.get(c.field),
        "voided" | "kind" => true,
        _ => false,
    };
    changes.then(|| Witness::at(c.field))
}

/// CDX-010: the stored parts of a `words` article stay (Stage 3 §4). Every
/// way of taking a part away (`detach`, `unlink`, `revise`, `prune_files`)
/// ends in the removal of its attachment link, so one rule covers them.
pub const CDX_010: Rule = Rule {
    id: "CDX-010",
    rev: 1,
    says: "Only the owner detaches a stored part of a words article: Flynn's words are never edited",
    fix: "append a new part instead; ask Flynn if a part is wrong",
    gem: "rules/CDX-010",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["links"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(parts_stay),
};

fn parts_stay(c: &Change<'_>) -> Option<Witness> {
    if c.field != "links" || c.role == Role::Owner {
        return None;
    }
    let rec = c.before.links.get(c.link?)?;
    let from = flynnos_items::model::id_of_ref(&rec.from)?;
    let a = c.before.items.get(&from)?;
    (rec.ty == ATTACHMENT && is_words(a)).then(|| Witness::at("links"))
}

/// CDX-011: the body, the file name and the type of a `words` article are
/// fixed, and it is not hidden.
pub const CDX_011: Rule = Rule {
    id: "CDX-011",
    rev: 1,
    says: "Only the owner sets body, changes file or type, or voids a words article: its text lives in its parts",
    fix: "leave body empty and append the text as a new part",
    gem: "rules/CDX-011",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["type", "body", "file", "voided", "kind"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::State(words_are_fixed),
};

fn words_are_fixed(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    if l.role() == Role::Owner {
        return None;
    }
    let a = l.item(id)?;
    let b = l.before(id);
    let field = |it: &ItemState, f: &str| it.fields.get(f).cloned();
    if let Some(b) = b.filter(|b| is_words(b)) {
        if !is_words(a) {
            return Some(Witness::at(if a.kind == ARTICLE { "type" } else { "kind" }));
        }
        if a.voided && !b.voided {
            return Some(Witness::at("voided"));
        }
        if field(b, "file").is_some() && field(a, "file") != field(b, "file") {
            return Some(Witness::at("file"));
        }
    }
    if is_words(a) {
        let had = b.and_then(|b| field(b, "body"));
        let has = field(a, "body").filter(|v| v.as_str().is_none_or(|s| !s.is_empty()));
        if has.is_some() && has != had {
            return Some(Witness::at("body"));
        }
    }
    None
}

/// CDX-012: an `owner` or `owner_confirmed` label is the owner's.
pub const CDX_012: Rule = Rule {
    id: "CDX-012",
    rev: 1,
    says: "Only the owner writes an owner or owner_confirmed label on an article, or changes one",
    fix: "use relayed for words an agent wrote down; Flynn confirms them",
    gem: "rules/CDX-012",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["label"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(label_is_the_owners),
};

fn label_is_the_owners(c: &Change<'_>) -> Option<Witness> {
    if c.field != "label" || c.role == Role::Owner {
        return None;
    }
    let owned = |s: &str| matches!(s, "owner" | "owner_confirmed");
    let was = c
        .before
        .items
        .get(&c.item)
        .and_then(|b| b.fields.get("label"))
        .and_then(Value::as_str);
    let to = c.value.and_then(Value::as_str);
    (to != was && (to.is_some_and(owned) || was.is_some_and(owned))).then(|| Witness::at("label"))
}

/// CDX-013: a repo file name belongs to one words article.
pub const CDX_013: Rule = Rule {
    id: "CDX-013",
    rev: 1,
    says: "A words article's file name is unique among words articles",
    fix: "append to the existing words article for that file",
    gem: "rules/CDX-013",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["file", "type", "voided"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::State(file_unique),
};

fn file_unique(l: &Look<'_>, id: ItemId) -> Option<Witness> {
    let it = l.item(id)?;
    if it.voided || !is_words(it) {
        return None;
    }
    let file = it.fields.get("file").and_then(Value::as_str)?;
    let others: Vec<ItemId> = l
        .items_with_prefix(crate::kinds::PREFIX)
        .into_iter()
        .filter(|c| {
            c.id != id
                && !c.voided
                && is_words(c)
                && c.fields.get("file").and_then(Value::as_str) == Some(file)
        })
        .map(|c| c.id)
        .collect();
    (!others.is_empty()).then(|| Witness::with("file", others))
}

/// CDX-014: a `flynn-saw` claim says Flynn saw it himself (RL-78), so only
/// Flynn writes one (FT-938). An agent that relays what he saw marks it
/// `source-says` with the source; claims already marked stay as they are,
/// whole: what they apply to and when included (FT-1548).
pub const CDX_014: Rule = Rule {
    id: "CDX-014",
    rev: 3,
    says: "Only Flynn marks a claim flynn-saw, or changes or drops one: it says he saw it himself",
    fix: "mark it source-says and name the source (\"Flynn, in chat\"), and leave his claims as they are; Flynn marks and edits them from PORTAL",
    gem: "rules/CDX-014",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["claims"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(flynn_saw_is_flynns),
};

/// A claim value without its `null` members, which say the same as none.
fn without_nulls(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), without_nulls(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The `flynn-saw` claims in a claims list, each whole: id, text, source,
/// what it applies to and when.
fn saw_claims(list: &[Value]) -> Vec<Value> {
    list.iter()
        .filter(|c| c.get("mark").and_then(Value::as_str) == Some("flynn-saw"))
        .map(|c| {
            let mut c = without_nulls(c);
            if let Some(t) = c.get("text").and_then(Value::as_str) {
                c["text"] = t.trim().into();
            }
            c
        })
        .collect()
}

fn flynn_saw_is_flynns(c: &Change<'_>) -> Option<Witness> {
    if c.field != "claims" || c.role == Role::Owner || c.writer_is_flynn {
        return None;
    }
    // with the ids a read shows, so claims from before ids compare by the
    // ids this write gives them
    let before = c
        .before
        .items
        .get(&c.item)
        .map(claim_ids::shown)
        .unwrap_or_default();
    let had = saw_claims(&before);
    let now = saw_claims(c.value.and_then(Value::as_array).map_or(&[], Vec::as_slice));
    // FT-1023: each flynn-saw claim already there stays whole, as he left
    // it: an agent neither drops one nor edits anything on it (an edit of
    // any part, or of the mark, shows as a drop)
    let mut left = now.clone();
    for h in &had {
        match left.iter().position(|n| n == h) {
            Some(i) => {
                left.swap_remove(i);
            }
            None => return Some(Witness::at("claims")),
        }
    }
    // and any more than were there is new (only Flynn marks one)
    (!left.is_empty()).then(|| Witness::at("claims"))
}

/// CDX-015: the review receipt (`reviewed`, FT-1031) says Flynn read this
/// exact version himself, so only Flynn writes or clears it, and only with
/// the version the article stands at as he writes it (what he read). An
/// agent's rollback or undo that would move it is refused the same way.
pub const CDX_015: Rule = Rule {
    id: "CDX-015",
    rev: 1,
    says: "Only Flynn marks an article read, and only for the version it stands at: the receipt says he read that version himself",
    fix: "leave `reviewed` alone; Flynn presses I've read it in PORTAL (review_article)",
    gem: "rules/CDX-015",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &[ARTICLE],
        fields: &["reviewed"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::Change(receipt_is_flynns),
};

fn receipt_is_flynns(c: &Change<'_>) -> Option<Witness> {
    if c.field != "reviewed" {
        return None;
    }
    let before = c.before.items.get(&c.item);
    let was = before.and_then(|b| b.fields.get("reviewed"));
    if c.value == was {
        return None;
    }
    if c.role != Role::Owner && !c.writer_is_flynn {
        return Some(Witness::at("reviewed"));
    }
    // Flynn may clear it; a value names the version there now, never one
    // he has not seen (a create has no version to have read)
    match c.value {
        None | Some(Value::Null) => None,
        Some(v) => {
            let now = before.map(|b| u64::from(b.version));
            (v.as_u64() != now || now.is_none()).then(|| Witness::at("reviewed"))
        }
    }
}

pub fn pack() -> RulePack {
    RulePack {
        plugin: "codex",
        rules: vec![
            CDX_001, CDX_002, CDX_010, CDX_011, CDX_012, CDX_013, CDX_014, CDX_015, CDX_016,
        ],
    }
}
