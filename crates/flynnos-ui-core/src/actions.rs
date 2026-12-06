//! The one actions registry. An action is defined once (id, title, scope,
//! default keys, GEM page) and that single definition drives the keymap,
//! which-key, the ⌘K / `:` palette, the status-bar key hints and help.
//!
//! **Key scopes.** Every action lives in a scope: global, a screen, a panel
//! or an overlay (viewer, editor, palette). The active scopes form a chain,
//! outermost first: global → screen → focused panel → overlay. A key in an
//! inner scope wins over the same key outside it, but only when the inner
//! action says so explicitly with [`Action::override_key`]; any other clash
//! (within one scope, or against a parent scope) is refused at registration.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::keys::{KeyParseError, KeyPress, KeySeq};

/// A stable action id such as `ui.palette.open` or `tickets.sort`. The part
/// before the first `.` names the lens (or `ui` for the core) that owns it.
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

/// Where a key binding applies.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// Everywhere.
    Global,
    /// One screen (`main`, a lens screen such as `tickets.list`).
    Screen(String),
    /// One panel while it has focus (`tickets`, `logs`).
    Panel(String),
    /// One overlay while it is open (`palette`, `tickets.viewer`).
    Overlay(String),
}

impl Scope {
    pub fn screen(s: &str) -> Scope {
        Scope::Screen(s.to_string())
    }

    pub fn panel(s: &str) -> Scope {
        Scope::Panel(s.to_string())
    }

    pub fn overlay(s: &str) -> Scope {
        Scope::Overlay(s.to_string())
    }

    /// Nesting depth: global 0, screen 1, panel 2, overlay 3.
    pub fn depth(&self) -> u8 {
        match self {
            Scope::Global => 0,
            Scope::Screen(_) => 1,
            Scope::Panel(_) => 2,
            Scope::Overlay(_) => 3,
        }
    }

    /// Whether two scopes can be active at the same time. Scopes at
    /// different depths may nest (any panel can be on any screen), so they
    /// can; two different scopes at the same depth never are.
    fn can_nest_with(&self, other: &Scope) -> bool {
        self == other || self.depth() != other.depth()
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::Global => f.write_str("global"),
            Scope::Screen(s) => write!(f, "screen {s}"),
            Scope::Panel(s) => write!(f, "panel {s}"),
            Scope::Overlay(s) => write!(f, "overlay {s}"),
        }
    }
}

/// One action. Build it with [`Action::new`] and the chained setters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub id: ActionId,
    /// What the palette and which-key show.
    pub title: String,
    pub scope: Scope,
    /// Default keys, in display order (the first one is shown in hints).
    pub keys: Vec<KeySeq>,
    /// Keys of this action that deliberately shadow the same (or an
    /// overlapping) key in an outer scope.
    pub overrides: BTreeSet<KeySeq>,
    /// The GEM page that documents it, `plugin/section/name` (read over MCP
    /// at `gem://plugin/section/name`).
    pub gem: String,
    /// Short label for the status-bar key hints; `None` keeps it out of the
    /// footer (it stays in the palette and help).
    pub footer: Option<String>,
    /// Keep this hint in the footer even when space is short.
    pub pinned: bool,
}

impl Action {
    /// A new global action. Its GEM page defaults to section 1 (commands)
    /// of its owner: `ui.palette.open` documents at `ui/1/ui.palette.open`.
    pub fn new(id: &str, title: &str) -> Self {
        let id = ActionId::from(id);
        let gem = format!("{}/1/{}", id.owner(), id);
        Action {
            id,
            title: title.to_string(),
            scope: Scope::Global,
            keys: Vec::new(),
            overrides: BTreeSet::new(),
            gem,
            footer: None,
            pinned: false,
        }
    }

    fn parse(&self, key: &str) -> KeySeq {
        match KeySeq::parse(key) {
            Ok(seq) => seq,
            Err(e) => panic!("action {}: {e}", self.id),
        }
    }

    /// Adds a default key from a static string. Panics on a malformed key:
    /// built-in bindings are literals checked by tests. Bindings that come
    /// from data (the config file) go through [`Registry::rebind`], which
    /// returns an error instead.
    #[must_use]
    pub fn key(mut self, key: &str) -> Self {
        let seq = self.parse(key);
        self.keys.push(seq);
        self
    }

    /// Adds a key that deliberately wins over an outer scope's use of it
    /// (the viewer's `K` over the global `K`).
    #[must_use]
    pub fn override_key(mut self, key: &str) -> Self {
        let seq = self.parse(key);
        self.keys.push(seq.clone());
        self.overrides.insert(seq);
        self
    }

    /// Sets the scope.
    #[must_use]
    pub fn scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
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

    /// Shows it in the footer and never drops it for lack of space.
    #[must_use]
    pub fn pinned(mut self, label: &str) -> Self {
        self.footer = Some(label.to_string());
        self.pinned = true;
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

/// Why an action, binding or lens was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryError {
    DuplicateId(ActionId),
    EmptyTitle(ActionId),
    EmptyGem(ActionId),
    /// The same key sequence is already bound in this scope or an outer one.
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
    /// A lens id that is empty, contains a dot, or is reserved (`ui`).
    BadLensId(String),
    /// A lens with this id is already installed.
    DuplicateLens(String),
    /// A lens used a scope it does not own (another lens's, or the core's).
    ScopeNotOwned {
        lens: String,
        scope: Scope,
    },
    /// A key that no lens may bind (the leader, `?`, `⌘K`, `:`, `⌘Q`, `f`;
    /// `esc` outside the lens's own overlays).
    ProtectedKey(KeySeq),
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
            RegistryError::BadLensId(id) => write!(
                f,
                "lens id {id:?} is not allowed (empty, has a dot, or reserved)"
            ),
            RegistryError::DuplicateLens(id) => write!(f, "lens {id} is already installed"),
            RegistryError::ScopeNotOwned { lens, scope } => {
                write!(f, "lens {lens} may not bind keys in {scope}")
            }
            RegistryError::ProtectedKey(k) => write!(f, "{k} is reserved for the core"),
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
    /// The first key that works now, as shown (`⌘K`), or empty.
    pub keys: String,
    pub gem: String,
}

/// One key hint in the status bar: `⌘K command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FooterHint {
    pub id: ActionId,
    pub keys: String,
    pub label: String,
    /// Never dropped for lack of space.
    pub pinned: bool,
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

fn overlaps(a: &KeySeq, b: &KeySeq) -> bool {
    a.starts_with(b.keys()) || b.starts_with(a.keys())
}

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    /// Adds an action, refusing duplicate ids, missing titles or GEM pages,
    /// and keys that clash in its scope or with an outer scope.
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
        Self::check_against(&action, self.actions.iter())?;
        self.actions.push(action);
        Ok(())
    }

    /// Removes every action owned by `owner` (a lens being uninstalled).
    pub fn remove_owner(&mut self, owner: &str) {
        self.actions.retain(|a| a.id.owner() != owner);
    }

    /// Replaces the keys of one action with keys given as text (from the
    /// config file). Fails without changing anything on a bad key or clash.
    pub fn rebind(&mut self, id: &ActionId, keys: &[&str]) -> Result<(), RegistryError> {
        self.rebind_many(&[(id.clone(), keys.to_vec())])
    }

    /// Rebinds several actions at once, all or nothing: the result is
    /// checked as a whole, so two actions can swap keys. A rebound key that
    /// shadows an outer scope must be one the action already overrides.
    pub fn rebind_many(&mut self, changes: &[(ActionId, Vec<&str>)]) -> Result<(), RegistryError> {
        let mut next = self.clone();
        for (id, keys) in changes {
            let idx = next
                .actions
                .iter()
                .position(|a| &a.id == id)
                .ok_or_else(|| RegistryError::UnknownAction(id.clone()))?;
            let seqs = keys
                .iter()
                .map(|k| KeySeq::parse(k))
                .collect::<Result<Vec<_>, _>>()
                .map_err(RegistryError::BadKey)?;
            let a = &mut next.actions[idx];
            a.overrides.retain(|o| seqs.contains(o));
            a.keys = seqs;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }

    /// Checks every action against every other one.
    pub fn validate(&self) -> Result<(), RegistryError> {
        for (i, a) in self.actions.iter().enumerate() {
            Self::check_against(a, self.actions[..i].iter())?;
        }
        Ok(())
    }

    fn check_against<'a>(
        new: &Action,
        existing: impl Iterator<Item = &'a Action>,
    ) -> Result<(), RegistryError> {
        // Within the action's own keys.
        for (i, seq) in new.keys.iter().enumerate() {
            for other in &new.keys[..i] {
                if other == seq {
                    return Err(RegistryError::KeyTaken {
                        keys: seq.clone(),
                        by: new.id.clone(),
                    });
                }
                if overlaps(other, seq) {
                    return Err(RegistryError::KeyPrefix {
                        keys: seq.clone(),
                        other: other.clone(),
                        by: new.id.clone(),
                    });
                }
            }
        }
        for a in existing.filter(|a| a.id != new.id) {
            if !a.scope.can_nest_with(&new.scope) {
                continue;
            }
            for seq in &new.keys {
                for other in &a.keys {
                    if !overlaps(seq, other) {
                        continue;
                    }
                    // Across scopes the inner action may shadow the outer
                    // one, if it says so for this key.
                    let allowed = match new.scope.depth().cmp(&a.scope.depth()) {
                        std::cmp::Ordering::Greater => new.overrides.contains(seq),
                        std::cmp::Ordering::Less => a.overrides.contains(other),
                        std::cmp::Ordering::Equal => false,
                    };
                    if allowed {
                        continue;
                    }
                    return Err(if seq == other {
                        RegistryError::KeyTaken {
                            keys: seq.clone(),
                            by: a.id.clone(),
                        }
                    } else {
                        RegistryError::KeyPrefix {
                            keys: seq.clone(),
                            other: other.clone(),
                            by: a.id.clone(),
                        }
                    });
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

    /// The keymap for a chain of active scopes, outermost first. Inner
    /// bindings replace outer ones they overlap.
    pub fn keymap_for(&self, chain: &[Scope]) -> Keymap {
        let mut bindings: BTreeMap<KeySeq, ActionId> = BTreeMap::new();
        for scope in chain {
            for a in self.actions.iter().filter(|a| &a.scope == scope) {
                for seq in &a.keys {
                    bindings.retain(|k, _| !overlaps(k, seq));
                    bindings.insert(seq.clone(), a.id.clone());
                }
            }
        }
        Keymap { bindings }
    }

    /// The keymap with only the global scope active.
    pub fn keymap(&self) -> Keymap {
        self.keymap_for(&[Scope::Global])
    }

    /// The first key that runs `a` under `keymap`, as shown.
    fn live_key(a: &Action, keymap: &Keymap) -> String {
        a.keys
            .iter()
            .find(|k| keymap.get(k) == Some(&a.id))
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    /// The palette rows for `query` among the actions of the active scopes,
    /// best match first. An empty query lists them in registration order.
    pub fn palette_for(&self, query: &str, chain: &[Scope]) -> Vec<PaletteEntry> {
        let keymap = self.keymap_for(chain);
        let q = query.trim().to_lowercase();
        let mut scored: Vec<(u32, usize, &Action)> = self
            .actions
            .iter()
            .enumerate()
            .filter(|(_, a)| chain.contains(&a.scope))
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
                keys: Self::live_key(a, &keymap),
                gem: a.gem.clone(),
            })
            .collect()
    }

    /// The palette with only global actions.
    pub fn palette(&self, query: &str) -> Vec<PaletteEntry> {
        self.palette_for(query, &[Scope::Global])
    }

    /// The status-bar key hints for the active scopes: inner scopes first,
    /// then outer ones, registration order within a scope. Hints whose key
    /// is shadowed by an inner scope are dropped.
    pub fn footer_for(&self, chain: &[Scope]) -> Vec<FooterHint> {
        let keymap = self.keymap_for(chain);
        let mut out = Vec::new();
        for scope in chain.iter().rev() {
            for a in self.actions.iter().filter(|a| &a.scope == scope) {
                let Some(label) = a.footer.clone() else {
                    continue;
                };
                let keys = Self::live_key(a, &keymap);
                if keys.is_empty() {
                    continue;
                }
                out.push(FooterHint {
                    id: a.id.clone(),
                    keys,
                    label,
                    pinned: a.pinned,
                });
            }
        }
        out
    }

    /// The footer with only the global scope active.
    pub fn footer(&self) -> Vec<FooterHint> {
        self.footer_for(&[Scope::Global])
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

/// Key sequences to actions, for one chain of active scopes.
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
        // Within one action's own keys, too.
        assert!(matches!(
            r.register(Action::new("ui.w", "w").key("g").key("g g")),
            Err(RegistryError::KeyPrefix { .. })
        ));
        assert!(matches!(
            r.register(Action::new("ui.v", "v").key("x").key("x")),
            Err(RegistryError::KeyTaken { .. })
        ));
    }

    #[test]
    fn inner_scopes_need_an_explicit_override() {
        let mut r = reg();
        let panel = Scope::panel("tickets");
        assert!(matches!(
            r.register(Action::new("t.a", "a").scope(panel.clone()).key("cmd-k")),
            Err(RegistryError::KeyTaken { .. })
        ));
        assert!(
            r.register(Action::new("t.b", "b").scope(panel.clone()).key("ctrl-w"))
                .is_err()
        );
        r.register(
            Action::new("t.c", "c")
                .scope(panel.clone())
                .override_key("ctrl-w"),
        )
        .unwrap();
        let km = r.keymap_for(&[Scope::Global, panel.clone()]);
        let ctrl_w = KeyPress::parse("ctrl-w").unwrap();
        assert_eq!(km.feed(&[], ctrl_w), KeyMatch::Action("t.c".into()));
        assert_eq!(
            r.keymap().feed(&[], ctrl_w),
            KeyMatch::Pending,
            "outside the panel the global sequences still work"
        );
        // Two different panels never clash with each other.
        r.register(
            Action::new("l.c", "c")
                .scope(Scope::panel("logs"))
                .override_key("ctrl-w"),
        )
        .unwrap();
        // Within one scope, a clash is refused even with overrides.
        assert!(
            r.register(Action::new("t.d", "d").scope(panel).override_key("ctrl-w"))
                .is_err()
        );
    }

    #[test]
    fn a_global_key_cannot_land_under_an_inner_key_without_its_override() {
        let mut r = Registry::new();
        r.register(
            Action::new("t.k", "page up")
                .scope(Scope::overlay("viewer"))
                .override_key("K"),
        )
        .unwrap();
        // Registered later, the global K is fine: the overlay overrides it.
        r.register(Action::new("ui.gem", "GEM page").key("K"))
            .unwrap();
        r.register(
            Action::new("t.j", "page down")
                .scope(Scope::overlay("viewer"))
                .key("J"),
        )
        .unwrap();
        // A global key the overlay does not override is refused.
        assert!(r.register(Action::new("ui.j", "j").key("J")).is_err());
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
    fn batch_rebind_can_swap_keys_and_rolls_back_whole() {
        let mut r = reg();
        let left = ActionId::from("ui.focus.left");
        let right = ActionId::from("ui.focus.right");
        r.rebind_many(&[
            (left.clone(), vec!["ctrl-w l"]),
            (right.clone(), vec!["ctrl-w h"]),
        ])
        .unwrap();
        assert_eq!(r.get(&left).unwrap().key_label(), "^W l");
        assert_eq!(r.get(&right).unwrap().key_label(), "^W h");
        assert!(
            r.rebind_many(&[(left.clone(), vec!["x"]), (right, vec!["cmd-k"])])
                .is_err()
        );
        assert_eq!(r.get(&left).unwrap().key_label(), "^W l");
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
