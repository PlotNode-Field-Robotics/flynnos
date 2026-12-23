//! A never-touch unit cannot be reached by another name (FT-830).
//!
//! systemd lets one unit have several names (`Alias=`, or a symlink), so the
//! name in an order may be a harmless one for `ssh.service` or `reboot.target`.
//! Before anything runs, the helper asks systemd for the unit's real name and
//! every alias, and refuses when one of them is on the never-touch list, or
//! when it cannot tell.

use crate::allow::unit_denied;

/// The longest the question may take.
pub const SHOW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The argv that asks for every name of a unit.
pub fn show_argv(unit: &str) -> Vec<String> {
    [
        crate::allow::SYSTEMCTL,
        "--no-ask-password",
        "show",
        "--property=Id",
        "--property=Names",
        "--",
        unit,
    ]
    .iter()
    .map(ToString::to_string)
    .collect()
}

/// The names in the output of [`show_argv`] (`Id=` and `Names=`). None when
/// either line is missing or empty: that is not an answer.
pub fn parse_names(text: &str) -> Option<Vec<String>> {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .filter(|v| !v.trim().is_empty())
    };
    let id = value("Id=")?;
    let names = value("Names=")?;
    Some(
        std::iter::once(id)
            .chain(names.split_whitespace())
            .map(|n| n.trim().to_string())
            .collect(),
    )
}

/// May `unit` be changed, given what systemd calls it?
pub fn check(unit: &str, names: Result<Vec<String>, String>) -> Result<(), String> {
    let names = names.map_err(|e| format!("cannot tell the other names of {unit}: {e}"))?;
    if names.is_empty() {
        return Err(format!("cannot tell the other names of {unit}"));
    }
    match names.iter().find(|n| unit_denied(n)) {
        Some(n) => Err(format!("{unit} is also {n}, on the never-touch list")),
        None => Ok(()),
    }
}
