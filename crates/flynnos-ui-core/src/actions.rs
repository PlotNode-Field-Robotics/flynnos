//! The one actions registry. An action is defined once (id, title, default
//! keys, GEM page) and that single definition drives the keymap, which-key,
//! the ⌘K / `:` palette, the status-bar key hints and the help overlay.

use std::collections::BTreeMap;
use std::fmt;

use crate::keys::{KeyParseError, KeyPress, KeySeq};

/// A stable action id such as `ui.palette.open` or `tickets.open`. The part
/// before the first `.` names the plugin (or `ui` for the core) that owns it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActionId(String);

impl ActionId {
    pub fn new(id: impl Into<String>) -> Self {
        ActionId(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The owner: the text before the first `.`.
    pub fn owner(&self) -> &str {
        self.0.split('.').next().unwrap_or("")
    }
}

impl From<&str> for ActionId {
    fn from(s: &str) -> Self {
        ActionId(s.to_string())
    }
}

impl fmt::Display for ActionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One action. Build it with [`Action::new`] and the chained setters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub id: ActionId,
    /// What the palette and which-key show.
    pub title: String,
    /// Default keys, in display order (the first one is shown in hints).
    pub keys: Vec<KeySeq>,
    /// The GEM page that documents it, `plugin/section/name` (read over MCP
    /// at `gem://plugin/section/name`).
    pub gem: String,
    /// Short label for the status-bar key hints; `None` keeps it out of the
    /// footer (it stays in the palette and help).
    pub footer: Option<String>,
}

impl Action {
    /// A new action. Its GEM page defaults to section 1 (commands) of its
    /// owner: `ui.palette.open` documents at `ui/1/ui.palette.open`.
    pub fn new(id: &str, title: &str) -> Self {
        let id = ActionId::from(id);
        let gem = format!("{}/1/{}", id.owner(), id);
        Action {
            id,
            title: title.to_string(),
            keys: Vec::new(),
            gem,
            footer: None,
        }
    }

    /// Adds a default key from a static string. Panics on a malformed key:
    /// built-in bindings are literals checked by tests. Bindings that come
    /// from data (the config file) go through [`Registry::rebind`], which
    /// returns an error instead.
    #[must_use]
    pub fn key(mut self, key: &str) -> Self {
        match KeySeq::parse(key) {
            Ok(seq) => self.keys.push(seq),
            Err(e) => panic!("action {}: {e}", self.id),
        }
        self
    }

    /// Sets the GEM page id.
    #[must_use]
    pub fn gem(mut self, page: &str) -> Self {
        self.gem = page.to_string();
        self
    }

    /// Shows the action in the status-bar key hints with this label.
    #[must_use]
    pub fn footer(mut self, label: &str) -> Self {
        self.footer = Some(label.to_string());
        self
    }

    /// The label of the first key, or empty when unbound.
    pub fn key_label(&self) -> String {
        self.keys
            .first()
            .map(ToString::to_string)
            .unwrap_or_default()
    }
}

/// Why an action or binding was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    DuplicateId(ActionId),
    EmptyTitle(ActionId),
    EmptyGem(ActionId),
    /// The same key sequence is already bound to another action.
    KeyTaken {
        keys: KeySeq,
        by: ActionId,
    },
    /// One binding is a prefix of another (`g` and `g g`): the shorter one
    /// would hide the longer one.
    KeyPrefix {
        keys: KeySeq,
        other: KeySeq,
        by: ActionId,
    },
    UnknownAction(ActionId),
    BadKey(KeyParseError),
    /// A lens tried to register an action outside its own namespace.
    WrongNamespace {
        lens: String,
        id: ActionId,
    },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::DuplicateId(id) => write!(f, "action {id} is already registered"),
            RegistryError::EmptyTitle(id) => write!(f, "action {id} has no title"),
            RegistryError::EmptyGem(id) => write!(f, "action {id} has no GEM page"),
            RegistryError::KeyTaken { keys, by } => write!(f, "{keys} is already bound to {by}"),
            RegistryError::KeyPrefix { keys, other, by } => {
                write!(f, "{keys} and {other} (bound to {by}) overlap as prefixes")
            }
            RegistryError::UnknownAction(id) => write!(f, "no action {id}"),
            RegistryError::BadKey(e) => write!(f, "{e}"),
            RegistryError::WrongNamespace { lens, id } => {
                write!(
                    f,
                    "lens {lens} may only register {lens}.* actions, not {id}"
                )
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// Every action the UI knows, in registration order.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    actions: Vec<Action>,
}

/// One row of the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    pub id: ActionId,
    pub title: String,
    /// The first key, as shown (`⌘K`), or empty.
    pub keys: String,
    pub gem: String,
}

/// One key hint in the status bar: `⌘K command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FooterHint {
    pub id: ActionId,
    pub keys: String,
    pub label: String,
}

/// One row of the which-key popup: the next key and what it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhichKeyEntry {
    pub key: KeyPress,
    /// The action title, or `+N more` when the key starts a longer sequence.
    pub label: String,
    /// The action when this key completes a binding.
    pub action: Option<ActionId>,
}

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    /// Adds an action, refusing duplicate ids, missing titles or GEM pages,
    /// and keys that collide with an existing binding.
    pub fn register(&mut self, action: Action) -> Result<(), RegistryError> {
        if self.get(&action.id).is_some() {
            return Err(RegistryError::DuplicateId(action.id));
        }
        if action.title.trim().is_empty() {
            return Err(RegistryError::EmptyTitle(action.id));
        }
        if action.gem.trim().is_empty() {
            return Err(RegistryError::EmptyGem(action.id));
        }
        self.check_keys(&action.id, &action.keys)?;
        self.actions.push(action);
        Ok(())
    }

    /// Removes every action owned by `owner` (a lens being uninstalled).
    pub fn remove_owner(&mut self, owner: &str) {
        self.actions.retain(|a| a.id.owner() != owner);
    }

    /// Replaces the keys of one action with keys given as text (from the
    /// config file). Fails without changing anything on a bad key or a clash.
    pub fn rebind(&mut self, id: &ActionId, keys: &[&str]) -> Result<(), RegistryError> {
        let idx = self
            .actions
            .iter()
            .position(|a| &a.id == id)
            .ok_or_else(|| RegistryError::UnknownAction(id.clone()))?;
        let seqs = keys
            .iter()
            .map(|k| KeySeq::parse(k))
            .collect::<Result<Vec<_>, _>>()
            .map_err(RegistryError::BadKey)?;
        self.check_keys(id, &seqs)?;
        self.actions[idx].keys = seqs;
        Ok(())
    }

    fn check_keys(&self, id: &ActionId, keys: &[KeySeq]) -> Result<(), RegistryError> {
        for (i, seq) in keys.iter().enumerate() {
            // Within the new action's own list.
            for other in &keys[..i] {
                if other == seq {
                    return Err(RegistryError::KeyTaken {
                        keys: seq.clone(),
                        by: id.clone(),
                    });
                }
            }
            for a in self.actions.iter().filter(|a| &a.id != id) {
                for other in &a.keys {
                    if other == seq {
                        return Err(RegistryError::KeyTaken {
                            keys: seq.clone(),
                            by: a.id.clone(),
                        });
                    }
                    if other.starts_with(seq.keys()) || seq.starts_with(other.keys()) {
                        return Err(RegistryError::KeyPrefix {
                            keys: seq.clone(),
                            other: other.clone(),
                            by: a.id.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &ActionId) -> Option<&Action> {
        self.actions.iter().find(|a| &a.id == id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Action> {
        self.actions.iter()
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// The keymap derived from the registry.
    pub fn keymap(&self) -> Keymap {
        let mut bindings = BTreeMap::new();
        for a in &self.actions {
            for seq in &a.keys {
                bindings.insert(seq.clone(), a.id.clone());
            }
        }
        Keymap { bindings }
    }

    /// The palette rows for `query`, best match first. An empty query lists
    /// every action in registration order.
    pub fn palette(&self, query: &str) -> Vec<PaletteEntry> {
        let q = query.trim().to_lowercase();
        let mut scored: Vec<(u32, usize, &Action)> = self
            .actions
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                if q.is_empty() {
                    return Some((0, i, a));
                }
                let t = fuzzy_score(&q, &a.title.to_lowercase());
                let d = fuzzy_score(&q, a.id.as_str());
                t.max(d).map(|s| (s, i, a))
            })
            .collect();
        scored.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
        scored
            .into_iter()
            .map(|(_, _, a)| PaletteEntry {
                id: a.id.clone(),
                title: a.title.clone(),
                keys: a.key_label(),
                gem: a.gem.clone(),
            })
            .collect()
    }

    /// The status-bar key hints, in registration order.
    pub fn footer(&self) -> Vec<FooterHint> {
        self.actions
            .iter()
            .filter_map(|a| {
                let label = a.footer.clone()?;
                Some(FooterHint {
                    id: a.id.clone(),
                    keys: a.key_label(),
                    label,
                })
            })
            .collect()
    }
}

/// Subsequence match score: higher is better, `None` is no match. A prefix
/// beats a substring beats a scattered subsequence.
fn fuzzy_score(query: &str, text: &str) -> Option<u32> {
    if text.starts_with(query) {
        return Some(300);
    }
    if text.contains(query) {
        return Some(200);
    }
    let mut chars = text.chars();
    let mut gaps = 0u32;
    for q in query.chars() {
        let mut found = false;
        for c in chars.by_ref() {
            if c == q {
                found = true;
                break;
            }
            gaps += 1;
        }
        if !found {
            return None;
        }
    }
    Some(100u32.saturating_sub(gaps.min(99)))
}

/// Key sequences to actions, built from the registry.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    bindings: BTreeMap<KeySeq, ActionId>,
}

/// What a key press means given the keys already pending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyMatch {
    /// A full binding: run this action.
    Action(ActionId),
    /// A prefix of one or more bindings: wait for more, show which-key.
    Pending,
    /// Nothing starts this way.
    None,
}

impl Keymap {
    /// Matches `pending` followed by `key`.
    pub fn feed(&self, pending: &[KeyPress], key: KeyPress) -> KeyMatch {
        let mut seq = pending.to_vec();
        seq.push(key);
        let seq = KeySeq(seq);
        if let Some(id) = self.bindings.get(&seq) {
            return KeyMatch::Action(id.clone());
        }
        if self.bindings.keys().any(|k| k.starts_with(seq.keys())) {
            KeyMatch::Pending
        } else {
            KeyMatch::None
        }
    }

    /// The action bound to exactly `seq`.
    pub fn get(&self, seq: &KeySeq) -> Option<&ActionId> {
        self.bindings.get(seq)
    }

    /// Every binding.
    pub fn iter(&self) -> impl Iterator<Item = (&KeySeq, &ActionId)> {
        self.bindings.iter()
    }

    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// The which-key rows after `prefix`: each possible next key, with the
    /// action it runs or how many bindings continue past it.
    pub fn which_key(&self, prefix: &[KeyPress], registry: &Registry) -> Vec<WhichKeyEntry> {
        let mut next: BTreeMap<KeyPress, (Option<ActionId>, usize)> = BTreeMap::new();
        for (seq, id) in &self.bindings {
            if seq.0.len() > prefix.len() && seq.starts_with(prefix) {
                let k = seq.0[prefix.len()];
                let entry = next.entry(k).or_insert((None, 0));
                if seq.0.len() == prefix.len() + 1 {
                    entry.0 = Some(id.clone());
                } else {
                    entry.1 += 1;
                }
            }
        }
        next.into_iter()
            .map(|(key, (action, more))| {
                let label = match &action {
                    Some(id) => registry
                        .get(id)
                        .map(|a| a.title.clone())
                        .unwrap_or_else(|| id.to_string()),
                    None => format!("+{more} more"),
                };
                WhichKeyEntry { key, label, action }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> Registry {
        let mut r = Registry::new();
        r.register(
            Action::new("ui.palette.open", "Command palette")
                .key("cmd-k")
                .key(":"),
        )
        .unwrap();
        r.register(Action::new("ui.focus.left", "Focus left").key("ctrl-w h"))
            .unwrap();
        r.register(Action::new("ui.focus.right", "Focus right").key("ctrl-w l"))
            .unwrap();
        r
    }

    #[test]
    fn duplicate_ids_and_keys_are_refused() {
        let mut r = reg();
        assert!(matches!(
            r.register(Action::new("ui.palette.open", "again")),
            Err(RegistryError::DuplicateId(_))
        ));
        assert!(matches!(
            r.register(Action::new("ui.x", "x").key("cmd-k")),
            Err(RegistryError::KeyTaken { .. })
        ));
        assert!(matches!(
            r.register(Action::new("ui.y", "y").key("ctrl-w")),
            Err(RegistryError::KeyPrefix { .. })
        ));
        assert!(matches!(
            r.register(Action::new("ui.z", " ")),
            Err(RegistryError::EmptyTitle(_))
        ));
    }

    #[test]
    fn sequences_go_pending_then_match() {
        let r = reg();
        let km = r.keymap();
        let ctrl_w = KeyPress::parse("ctrl-w").unwrap();
        assert_eq!(km.feed(&[], ctrl_w), KeyMatch::Pending);
        assert_eq!(
            km.feed(&[ctrl_w], KeyPress::ch('h')),
            KeyMatch::Action("ui.focus.left".into())
        );
        assert_eq!(km.feed(&[ctrl_w], KeyPress::ch('x')), KeyMatch::None);
        let wk = km.which_key(&[ctrl_w], &r);
        assert_eq!(wk.len(), 2);
        assert_eq!(wk[0].label, "Focus left");
    }

    #[test]
    fn rebind_is_all_or_nothing() {
        let mut r = reg();
        let id = ActionId::from("ui.focus.left");
        assert!(r.rebind(&id, &["ctrl-w H", "bad key!"]).is_err());
        assert_eq!(r.get(&id).unwrap().key_label(), "^W h");
        assert!(r.rebind(&id, &["cmd-k"]).is_err());
        r.rebind(&id, &["alt-h"]).unwrap();
        assert_eq!(r.get(&id).unwrap().key_label(), "⌥H");
        assert!(matches!(
            r.rebind(&"ui.nope".into(), &["x"]),
            Err(RegistryError::UnknownAction(_))
        ));
    }

    #[test]
    fn palette_ranks_prefix_first() {
        let r = reg();
        let p = r.palette("focus");
        assert_eq!(p.len(), 2);
        let p = r.palette("cmd");
        assert_eq!(p[0].id.as_str(), "ui.palette.open");
        assert_eq!(p[0].keys, "⌘K");
        assert!(r.palette("zzzz").is_empty());
        assert_eq!(r.palette("").len(), 3);
    }
}
