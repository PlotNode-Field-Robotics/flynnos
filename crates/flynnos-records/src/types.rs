//! The closed list of record types (F-061.3) and the map from a registry
//! kind to its type.
//!
//! A *type* is one of [`RECORD_TYPES`]; a *kind* is a registry kind inside a
//! type. New kinds and fields inside a type are data edits; a new type is a
//! design decision, so the list is closed and [`check_registry`] refuses to
//! start a service whose registry has a kind that belongs to no type.

use flynnos_items::schema::{FieldType, Schema};

/// The fifteen record types.
pub const RECORD_TYPES: [&str; 15] = [
    "ticket",
    "project",
    "article",
    "asset",
    "place",
    "reading",
    "decision",
    "rule",
    "checkpoint",
    "open_loop",
    "person",
    "service",
    "device",
    "mark",
    // FT-860, F-085: notes, one shared kind any item can link to
    "note",
];

/// The ticket kinds (all numbered `FT`) and the category record.
const TICKET_KINDS: [&str; 11] = [
    "idea",
    "task",
    "chore",
    "errand",
    "maintenance",
    "purchase",
    "build",
    "bug",
    "question",
    "epic",
    "category",
];

/// The record type a registry kind belongs to, or `None` for a kind that
/// is in no type.
pub fn type_of(kind: &str) -> Option<&'static str> {
    let t = match kind {
        k if TICKET_KINDS.contains(&k) => "ticket",
        "project" | "stage" | "step" => "project",
        "article" => "article",
        "asset" => "asset",
        "place" => "place",
        "reading" => "reading",
        "decision" | "legacy_decision" => "decision",
        // a procedure is an instruction-record subtype (Stage 4)
        "rule" | "instruction" | "procedure" => "rule",
        "checkpoint" | "handoff" | "status_update" => "checkpoint",
        "open_loop" => "open_loop",
        "person" => "person",
        "service" => "service",
        "device" => "device",
        "mark" => "mark",
        "note" => "note",
        _ => return None,
    };
    Some(t)
}

/// Class 1 types are written freely by agents; class 2 types stay
/// `proposed` until the owner confirms them (F-061.1).
pub fn class_of(record_type: &str) -> Option<u8> {
    match record_type {
        "rule" | "project" => Some(2),
        t if RECORD_TYPES.contains(&t) => Some(1),
        _ => None,
    }
}

/// Every registered kind maps to one of the fifteen types, or the service
/// must not start.
pub fn check_registry(schema: &dyn Schema) -> Result<(), String> {
    let stray: Vec<&str> = schema
        .kinds()
        .iter()
        .map(|k| k.name.as_str())
        .filter(|k| type_of(k).is_none())
        .collect();
    if stray.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "kind {} is in none of the {} record types; a new type needs a decision",
            stray.join(", "),
            RECORD_TYPES.len()
        ))
    }
}

/// How deep a field's value nests: a scalar or a list of scalars is 1, a
/// flat object (or a list of flat objects, or a checklist) is 2.
pub fn depth(ty: &FieldType) -> usize {
    match ty {
        FieldType::Sensitive(t) => depth(t),
        FieldType::List { item, .. } => depth(item),
        FieldType::Object { fields } => 1 + fields.iter().map(|f| depth(&f.ty)).max().unwrap_or(0),
        FieldType::Checklist { .. } => 2,
        FieldType::OneOf(v) => v.iter().map(depth).max().unwrap_or(1),
        _ => 1,
    }
}

/// The most levels a payload field may have.
pub const MAX_DEPTH: usize = 2;

/// The one field allowed three levels (C-17): a Codex claim's `applies`.
/// Written as `kind.field`; a ticket to flatten it is on the Sea.
pub const GRANDFATHERED: &[&str] = &["article.claims"];
