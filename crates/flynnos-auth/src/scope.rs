//! Scopes: what a grant lets a client do.
//!
//! - `flynnos:read`: every read tool.
//! - `flynnos:write`: every write tool; needs `flynnos:read`.
//! - `<area>:read` / `<area>:write`: the same, limited to one area (an item
//!   kind or an `@` view). They are in the registry and the config syntax, but
//!   the kernel does not enforce them yet, so [`AREA_SCOPES_ENFORCED`] is false
//!   and the client config check refuses them.
//!
//! - `devices:read` / `devices:write` / `devices:shell` (docs/design/devices.md
//!   §4.4): device registry and read ops; device writes (R1 to R3 and EG4
//!   requests); the shell tool. The device hub checks them per op type.
//!   They are separate from `flynnos:*` and are not part of
//!   [`ScopeSet::full_agent`]: a client gets them only when its config lists
//!   them (F-030 #4 may preselect them for Claude later, devices.md Q10).
//!
//! Full agent = `flynnos:read flynnos:write`. Owner-only actions are in no
//! scope: there is no scope string that grants them.

use std::collections::BTreeSet;
use std::fmt;

pub const READ: &str = "flynnos:read";
pub const WRITE: &str = "flynnos:write";
pub const DEVICES_READ: &str = "devices:read";
pub const DEVICES_WRITE: &str = "devices:write";
pub const DEVICES_SHELL: &str = "devices:shell";

/// The areas an area scope may name.
pub const AREAS: &[&str] = &["tickets", "assets", "projects", "links", "logs", "system"];

/// False until the kernel checks the area of every item a call touches.
pub const AREA_SCOPES_ENFORCED: bool = false;

/// Is `s` a scope the registry knows?
pub fn known(s: &str) -> bool {
    s == READ
        || s == WRITE
        || s == DEVICES_READ
        || s == DEVICES_WRITE
        || s == DEVICES_SHELL
        || area_of(s).is_some()
}

/// `Some((area, write))` for an area scope.
pub fn area_of(s: &str) -> Option<(&str, bool)> {
    let (area, op) = s.split_once(':')?;
    if !AREAS.contains(&area) {
        return None;
    }
    match op {
        "read" => Some((area, false)),
        "write" => Some((area, true)),
        _ => None,
    }
}

/// A set of known scopes, kept sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeSet(BTreeSet<String>);

impl ScopeSet {
    pub fn new() -> ScopeSet {
        ScopeSet(BTreeSet::new())
    }

    /// `flynnos:read flynnos:write`.
    pub fn full_agent() -> ScopeSet {
        ScopeSet([READ.to_string(), WRITE.to_string()].into())
    }

    pub fn read_only() -> ScopeSet {
        ScopeSet([READ.to_string()].into())
    }

    /// Parse a space-separated scope string (RFC 6749 §3.3). Unknown scopes
    /// are an error naming the first one.
    pub fn parse(s: &str) -> Result<ScopeSet, String> {
        Self::from_iter_checked(s.split(' ').filter(|p| !p.is_empty()))
    }

    pub fn from_iter_checked<'a>(
        it: impl IntoIterator<Item = &'a str>,
    ) -> Result<ScopeSet, String> {
        let mut out = BTreeSet::new();
        for p in it {
            if !known(p) {
                return Err(format!("unknown scope {p:?}"));
            }
            out.insert(p.to_string());
        }
        Ok(ScopeSet(out))
    }

    pub fn contains(&self, s: &str) -> bool {
        self.0.contains(s)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    pub fn is_subset(&self, other: &ScopeSet) -> bool {
        self.0.is_subset(&other.0)
    }

    pub fn intersect(&self, other: &ScopeSet) -> ScopeSet {
        ScopeSet(self.0.intersection(&other.0).cloned().collect())
    }

    /// Any area scope in the set?
    pub fn has_area_scopes(&self) -> bool {
        self.iter().any(|s| area_of(s).is_some())
    }

    /// No write scope at all: the kernel call is made read-only.
    pub fn read_only_calls(&self) -> bool {
        !self
            .iter()
            .any(|s| s == WRITE || area_of(s).is_some_and(|(_, w)| w))
    }

    /// Consistency: `flynnos:write` needs `flynnos:read`; `<area>:write`
    /// needs `<area>:read` or `flynnos:read`.
    pub fn check_consistent(&self) -> Result<(), String> {
        if self.contains(WRITE) && !self.contains(READ) {
            return Err("flynnos:write needs flynnos:read".into());
        }
        if (self.contains(DEVICES_WRITE) || self.contains(DEVICES_SHELL))
            && !self.contains(DEVICES_READ)
        {
            return Err("devices:write and devices:shell need devices:read".into());
        }
        for s in self.iter() {
            if let Some((area, true)) = area_of(s)
                && !self.contains(READ)
                && !self.contains(&format!("{area}:read"))
            {
                return Err(format!("{s} needs {area}:read or flynnos:read"));
            }
        }
        Ok(())
    }

    /// The scope a tool call needs that this set lacks, if any. `write` is the
    /// tool's `write` flag. Area scopes are not consulted here (they are not
    /// enforced yet, and never granted while they are not).
    pub fn missing_for_tool(&self, write: bool) -> Option<&'static str> {
        if !self.contains(READ) {
            return Some(READ);
        }
        if write && !self.contains(WRITE) {
            return Some(WRITE);
        }
        None
    }
}

impl fmt::Display for ScopeSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let v: Vec<&str> = self.iter().collect();
        f.write_str(&v.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_and_unknown() {
        let s = ScopeSet::parse("flynnos:write  flynnos:read").unwrap();
        assert_eq!(s.to_string(), "flynnos:read flynnos:write");
        assert_eq!(s, ScopeSet::full_agent());
        assert!(ScopeSet::parse("").unwrap().is_empty());
        assert!(ScopeSet::parse("tickets:write logs:read").is_ok());
        for bad in [
            "owner",
            "flynnos:owner",
            "flynnos:admin",
            "tickets:delete",
            "nope:read",
            "READ",
        ] {
            assert!(ScopeSet::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_scope_string_names_an_owner_action() {
        for s in [
            "owner",
            "owner:write",
            "flynnos:owner",
            "user_rights",
            "sentry:write",
        ] {
            assert!(!known(s), "{s}");
        }
    }

    #[test]
    fn consistency() {
        assert!(
            ScopeSet::parse("flynnos:write")
                .unwrap()
                .check_consistent()
                .is_err()
        );
        assert!(ScopeSet::full_agent().check_consistent().is_ok());
        assert!(
            ScopeSet::parse("tickets:write")
                .unwrap()
                .check_consistent()
                .is_err()
        );
        assert!(
            ScopeSet::parse("tickets:read tickets:write")
                .unwrap()
                .check_consistent()
                .is_ok()
        );
        assert!(
            ScopeSet::parse("flynnos:read tickets:write")
                .unwrap()
                .check_consistent()
                .is_ok()
        );
    }

    #[test]
    fn device_scopes_are_known_apart_from_full_agent() {
        let d = ScopeSet::parse("devices:read devices:write devices:shell").unwrap();
        assert!(d.check_consistent().is_ok());
        assert!(!ScopeSet::full_agent().contains(DEVICES_READ));
        for s in ["devices:write", "devices:shell"] {
            assert!(
                ScopeSet::parse(s).unwrap().check_consistent().is_err(),
                "{s}"
            );
        }
        assert!(ScopeSet::parse("devices:admin").is_err());
    }

    #[test]
    fn tool_checks() {
        let ro = ScopeSet::read_only();
        assert_eq!(ro.missing_for_tool(false), None);
        assert_eq!(ro.missing_for_tool(true), Some(WRITE));
        assert!(ro.read_only_calls());
        let full = ScopeSet::full_agent();
        assert_eq!(full.missing_for_tool(true), None);
        assert!(!full.read_only_calls());
        assert_eq!(ScopeSet::new().missing_for_tool(false), Some(READ));
        assert!(ScopeSet::parse("tickets:read").unwrap().has_area_scopes());
    }
}
