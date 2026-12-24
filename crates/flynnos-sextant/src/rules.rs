//! The rules block shape (spec section 3.4). Stage 2 ships only the shape:
//! [`RuleRow`], [`RuleSource`], [`NoRules`] and the `rules_v` hash. Rule
//! content comes in a later stage.
//!
//! Trust boundary: a [`RuleRow`] can only be built from an owner-confirmed
//! [`Provenance`]. Item titles, comments, tags and plugin text have no way to
//! produce one, so they cannot reach `rules`, `goal` or the signed card.
//!
//! The struct fields are private, so outside this crate there is no struct
//! literal, and the only constructor is [`RuleRow::from_owner`], which needs a
//! [`Provenance::Owner`] holding an [`OwnerToken`] that has no public
//! constructor:
//!
//! ```compile_fail
//! use flynnos_sextant::rules::{RuleRow, RuleStrength};
//! // Private fields: no struct literal.
//! let _r = RuleRow {
//!     id: "RL-1".into(),
//!     strength: RuleStrength::Safety,
//!     scope: "all".into(),
//!     text: "x".into(),
//!     src: "F-1".into(),
//! };
//! ```
//!
//! ```compile_fail
//! use flynnos_sextant::rules::{OwnerToken, Provenance};
//! // The token cannot be built from outside the crate.
//! let _p = Provenance::Owner(OwnerToken(()));
//! ```
//!
//! ```compile_fail
//! use flynnos_sextant::rules::{OwnerToken, Provenance};
//! // Neither can its crate-private constructor be called.
//! let _p = Provenance::Owner(OwnerToken::new());
//! ```
//!
//! Without owner provenance the constructor refuses:
//!
//! ```
//! use flynnos_sextant::rules::{Provenance, RuleRow, RuleStrength};
//! let r = RuleRow::from_owner(&Provenance::Unconfirmed, "RL-1", RuleStrength::Must, "all", "x", "F-1");
//! assert!(r.is_err());
//! ```

use flynnos_items::View;
use flynnos_items::canon;
use serde_json::{Value, json};

/// Longest rule text, in characters.
pub const MAX_RULE_TEXT: usize = 300;

/// Proof that a rule record was confirmed by the owner. It has no public
/// constructor; the later rule plugin obtains one through the `owner-mint`
/// feature, which only that crate turns on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerToken(());

impl OwnerToken {
    #[cfg(any(test, feature = "owner-mint"))]
    pub(crate) fn new() -> Self {
        OwnerToken(())
    }

    /// Mint a token for an owner-confirmed rule record. Only available with
    /// the `owner-mint` feature; do not enable it anywhere else.
    #[cfg(feature = "owner-mint")]
    pub fn mint() -> Self {
        Self::new()
    }
}

/// Where a rule came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    /// Confirmed by the owner.
    Owner(OwnerToken),
    /// Anything else (item text, plugin text, agent suggestion).
    Unconfirmed,
}

/// Rule strength; order is the sort order (safety first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuleStrength {
    Safety,
    Must,
    Should,
}

impl RuleStrength {
    pub fn as_str(self) -> &'static str {
        match self {
            RuleStrength::Safety => "safety",
            RuleStrength::Must => "must",
            RuleStrength::Should => "should",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "safety" => Some(RuleStrength::Safety),
            "must" => Some(RuleStrength::Must),
            "should" => Some(RuleStrength::Should),
            _ => None,
        }
    }
}

/// Why a rule row was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    /// The provenance is not owner-confirmed.
    NotOwner,
    /// The id was empty after cleaning.
    EmptyId,
}

impl std::fmt::Display for RuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RuleError::NotOwner => f.write_str("rule is not owner-confirmed"),
            RuleError::EmptyId => f.write_str("rule id is empty"),
        }
    }
}

impl std::error::Error for RuleError {}

/// One row of the `rules` block: `{"id","str","scope","text","src"}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleRow {
    id: String,
    strength: RuleStrength,
    scope: String,
    text: String,
    src: String,
}

fn clean(s: &str, max_chars: usize) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).collect();
    t.trim().chars().take(max_chars).collect()
}

impl RuleRow {
    /// Build a row from an owner-confirmed source. Control characters are
    /// removed and `text` is cut to [`MAX_RULE_TEXT`] characters.
    pub fn from_owner(
        prov: &Provenance,
        id: &str,
        strength: RuleStrength,
        scope: &str,
        text: &str,
        src: &str,
    ) -> Result<RuleRow, RuleError> {
        if !matches!(prov, Provenance::Owner(_)) {
            return Err(RuleError::NotOwner);
        }
        let id = clean(id, 40);
        if id.is_empty() {
            return Err(RuleError::EmptyId);
        }
        Ok(RuleRow {
            id,
            strength,
            scope: clean(scope, 40),
            text: clean(text, MAX_RULE_TEXT),
            src: clean(src, 40),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn strength(&self) -> RuleStrength {
        self.strength
    }
    pub fn scope(&self) -> &str {
        &self.scope
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn src(&self) -> &str {
        &self.src
    }

    /// The row as JSON (keys `id`, `str`, `scope`, `text`, `src`).
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "str": self.strength.as_str(), "scope": self.scope,
               "text": self.text, "src": self.src})
    }

    /// The short form used on the card: `"<id> <text cut to max_chars>"`.
    pub fn card_line(&self, max_chars: usize) -> String {
        let t: String = self.text.chars().take(max_chars).collect();
        format!("{} {}", self.id, t)
    }
}

/// What a source holds but does not serve, and the owner should hear of
/// (FT-1879). It carries ids only, never a rule's text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleGaps {
    /// Live rules the owner once confirmed that no longer read as confirmed
    /// (changed since, or a field that cannot be read).
    pub altered: Vec<String>,
    /// Rules that were in force and that someone other than the owner put
    /// back to proposed: they wait for his yes.
    pub waiting: Vec<WaitingRule>,
    /// A safety rule has been in force before, and none is served now.
    pub no_safety: bool,
}

/// One rule that waits for the owner's yes again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingRule {
    pub id: String,
    /// The agent that took it out of force.
    pub by: String,
    /// It was a safety rule when it was last in force.
    pub safety: bool,
}

/// Where the rules come from. Implemented by the later rule plugin.
pub trait RuleSource {
    fn rules(&self, view: &View) -> Vec<RuleRow>;

    /// The rules left out that must not go unsaid.
    fn gaps(&self, _view: &View) -> RuleGaps {
        RuleGaps::default()
    }
}

/// Stage 2's source: no rules.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRules;

impl RuleSource for NoRules {
    fn rules(&self, _view: &View) -> Vec<RuleRow> {
        Vec::new()
    }
}

/// Sort safety, then must, then should; ties by id.
pub fn sort_rules(rows: &mut [RuleRow]) {
    rows.sort_by(|a, b| (a.strength, &a.id).cmp(&(b.strength, &b.id)));
}

/// Ask a source for its rules and return them in block order.
pub fn gather(source: &dyn RuleSource, view: &View) -> Vec<RuleRow> {
    let mut rows = source.rules(view);
    sort_rules(&mut rows);
    rows
}

/// The `rules` block as a JSON array, in block order.
pub fn rules_json(rows: &[RuleRow]) -> Value {
    let mut sorted = rows.to_vec();
    sort_rules(&mut sorted);
    Value::Array(sorted.iter().map(RuleRow::to_json).collect())
}

/// `rules_v`: `"r-"` plus the first 8 hex of the SHA-256 of the canonical
/// text of the rules array. For no rules (`[]`) this is `r-4f53cda1`.
pub fn rules_v(rows: &[RuleRow]) -> String {
    let h = canon::sha256_hex(canon::canonical(&rules_json(rows)).as_bytes());
    format!("r-{}", &h[..8])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> Provenance {
        Provenance::Owner(OwnerToken::new())
    }

    fn row(id: &str, s: RuleStrength, text: &str) -> RuleRow {
        RuleRow::from_owner(&owner(), id, s, "all", text, "F-0").unwrap()
    }

    #[test]
    fn no_rules_hash_is_the_hash_of_empty_array() {
        assert_eq!(rules_v(&[]), "r-4f53cda1");
        assert!(NoRules.rules(&View::default()).is_empty());
    }

    #[test]
    fn unconfirmed_is_refused() {
        let r = RuleRow::from_owner(
            &Provenance::Unconfirmed,
            "RL-1",
            RuleStrength::Must,
            "all",
            "x",
            "F-0",
        );
        assert_eq!(r, Err(RuleError::NotOwner));
        let r = RuleRow::from_owner(&owner(), " \n", RuleStrength::Must, "all", "x", "F-0");
        assert_eq!(r, Err(RuleError::EmptyId));
    }

    #[test]
    fn text_is_cleaned_and_capped() {
        let long = "a".repeat(400);
        let r = row("RL-1", RuleStrength::Must, &format!("hi\u{7}\n{long}"));
        assert_eq!(r.text().chars().count(), MAX_RULE_TEXT);
        assert!(r.text().starts_with("hia"));
        assert!(!r.text().chars().any(char::is_control));
    }

    #[test]
    fn order_is_strength_then_id_and_hash_ignores_input_order() {
        let a = row("RL-2", RuleStrength::Should, "c");
        let b = row("RL-3", RuleStrength::Safety, "a");
        let c = row("RL-1", RuleStrength::Must, "b");
        let d = row("RL-0", RuleStrength::Must, "d");
        let mut v = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        sort_rules(&mut v);
        let ids: Vec<&str> = v.iter().map(RuleRow::id).collect();
        assert_eq!(ids, ["RL-3", "RL-0", "RL-1", "RL-2"]);
        assert_eq!(rules_v(&[a, b, c, d]), rules_v(&v));
    }

    #[test]
    fn hash_changes_with_content() {
        let a = row("RL-1", RuleStrength::Must, "one");
        let b = row("RL-1", RuleStrength::Must, "two");
        assert_ne!(rules_v(std::slice::from_ref(&a)), rules_v(&[b]));
        assert_ne!(rules_v(&[a]), rules_v(&[]));
    }

    #[test]
    fn row_json_shape() {
        let r = row("RL-1", RuleStrength::Safety, "Never x");
        assert_eq!(
            canon::canonical(&r.to_json()),
            r#"{"id":"RL-1","scope":"all","src":"F-0","str":"safety","text":"Never x"}"#
        );
        assert_eq!(RuleStrength::parse("must"), Some(RuleStrength::Must));
        assert_eq!(RuleStrength::parse("x"), None);
    }
}
