//! What is a page and what is a section: the fixed list (FT-711).
//!
//! A thing gets a page of its own only when it needs explaining by itself.
//! Everything else is a section of a bigger page, and [`home`] says of which
//! one. Flynn approves changes to this list: otherwise a page could be dodged
//! by calling it a section.
//!
//! Some of those bigger pages are about no single registered thing (a family
//! of commands, one part of the settings file). They are the [`hosts`].

use crate::surface::Item;

/// The pages that only hold sections: folder, id, and the text of their spec.
/// The spec is the title alone: a thing added to or taken from the page
/// answers for its own section.
const HOSTS: &[(&str, &str, &str)] = &[
    (
        "command",
        "flynnos",
        "flynnos: help, version and the options every command takes",
    ),
    (
        "command",
        "flynnos check",
        "Check the settings file and look at earlier versions",
    ),
    (
        "command",
        "flynnos apply",
        "Put new settings in place, keep them or go back",
    ),
    (
        "command",
        "flynnos migrate",
        "Make the one settings file out of the old ones",
    ),
    (
        "command",
        "flynnos bridge",
        "Connect an app to FlynnOS over SSH",
    ),
    (
        "command",
        "flynnos-anchor",
        "flynnos-anchor: the Claude Code hook and status line",
    ),
    (
        "command",
        "flynnos-mcp",
        "flynnos-mcp: the server agents talk to, and its options",
    ),
    (
        "command",
        "flynnos-periscope",
        "flynnos-periscope: reads GitHub",
    ),
    (
        "command",
        "flynnos-pin",
        "flynnos-pin: writes confirmed procedures to disk",
    ),
    (
        "command",
        "flynnos-resolver",
        "flynnos-resolver: answers names on the home network",
    ),
    ("command", "helpers", "Small helper programs"),
    (
        "command",
        "flynnosd",
        "flynnosd: run it, look at it, and the options every command takes",
    ),
    (
        "command",
        "flynnosd install",
        "Install flynnosd as a service, or remove it",
    ),
    (
        "command",
        "flynnosd export",
        "Export, import and check the data",
    ),
    ("command", "flynnosd grants", "Which apps may connect"),
    ("command", "flynnosd owner", "Things only the owner may do"),
    (
        "command",
        "flynnosd secrets",
        "Passwords and keys for devices",
    ),
    (
        "settings",
        "flynnos",
        "The settings file: machines, devices, the Portal and the plugin",
    ),
    (
        "settings",
        "flynnosd",
        "flynnosd: folders, time zone, log and health page",
    ),
    (
        "settings",
        "flynnosd.ci_mqtt",
        "GitHub status on Home Assistant",
    ),
    (
        "settings",
        "flynnosd.device",
        "Devices and how to reach them",
    ),
    (
        "settings",
        "flynnosd.ha_export",
        "FlynnOS numbers on Home Assistant",
    ),
    (
        "settings",
        "flynnosd.ha_read",
        "Readings from Home Assistant",
    ),
    (
        "settings",
        "flynnosd.ha_registry",
        "Places and devices from Home Assistant",
    ),
    ("settings", "flynnosd.kora", "Kora, the device-watch brain"),
    (
        "settings",
        "flynnosd.notify",
        "Notifications through Home Assistant",
    ),
    ("settings", "flynnosd.portal", "The Portal"),
    (
        "settings",
        "flynnosd.records",
        "Rules, handoffs and imports",
    ),
    ("settings", "flynnosd.remote", "The remote door for apps"),
    (
        "settings",
        "flynnosd.sextant",
        "The brief and the safety gate",
    ),
    ("settings", "flynnosd.ssh", "The SSH doors"),
    (
        "settings",
        "flynnosd.store",
        "How the data is kept and signed",
    ),
    (
        "settings",
        "flynnosd.up",
        "Up or down: the checks and what they check",
    ),
    ("settings", "periscope", "flynnos-periscope's settings"),
    ("settings", "resolver", "flynnos-resolver's settings"),
    ("guide", "links", "Links between records"),
    (
        "guide",
        "agent resources",
        "What an agent can read without a tool",
    ),
];

/// Pages about a program that registers no commands, so they hold no sections:
/// each is a page of its own (the owner's yes, 2026-12-30). Folder, id, and
/// the text of their spec, as for a host.
const PROGRAMS: &[(&str, &str, &str)] = &[
    (
        "command",
        "tentacle",
        "tentacle: Kora's probe on each device",
    ),
    (
        "command",
        "tentacle-act",
        "tentacle-act: the root helper for signed orders",
    ),
    (
        "command",
        "tentacle-fleet",
        "tentacle-fleet: updates every device's Tentacle",
    ),
    (
        "command",
        "flynnos-preview",
        "flynnos-preview: thumbnails and text from stored files",
    ),
    (
        "command",
        "eg4-reader",
        "eg4-reader: EG4 inverters to Home Assistant",
    ),
    (
        "command",
        "sok-reader",
        "sok-reader: a SOK battery to Home Assistant",
    ),
    (
        "command",
        "eero-reader",
        "eero-reader: the eero network to Home Assistant",
    ),
    (
        "command",
        "ecoflow-reader",
        "ecoflow-reader: an EcoFlow power station to Home Assistant",
    ),
];

/// The hosts as things to check, like any other page.
pub fn hosts() -> Vec<Item> {
    items(HOSTS)
}

/// Every page named in this file rather than registered by the code: the
/// hosts and the program pages.
pub fn listed() -> Vec<Item> {
    let mut v = hosts();
    v.extend(items(PROGRAMS));
    v
}

fn items(list: &[(&'static str, &str, &str)]) -> Vec<Item> {
    list.iter()
        .map(|(kind, id, title)| Item::new(kind, *id, *title, format!("host: {title}")))
        .collect()
}

/// The page (`folder`, `id`) a thing is a section of, or `None` when it has a
/// page of its own.
pub fn home(it: &Item) -> Option<(&'static str, String)> {
    let id = it.id.as_str();
    Some(match it.kind {
        "status" => ("item-kind", id.split_once('.')?.0.to_string()),
        "link-type" => ("guide", "links".into()),
        "mcp-prompt" | "mcp-resource" => ("guide", "agent resources".into()),
        "cli" => ("command", command(id).into()),
        "config-key" => ("settings", settings(id).into()),
        _ => return None,
    })
}

fn command(id: &str) -> &'static str {
    let (program, rest) = id.split_once(' ').unwrap_or((id, ""));
    let word = rest.split(' ').next().unwrap_or("");
    match program {
        "flynnos" => match word {
            "check" | "show" | "gen" => "flynnos check",
            "apply" | "keep" | "revert-now" | "revert-due" | "rollback" | "try-watch"
            | "--dry-run" | "--yes" | "--try" | "--expect" | "--why" | "--restart"
            | "--unrecorded" | "--ledger-data" | "--flynnosd-target" => "flynnos apply",
            "migrate" | "config" | "--undo" | "--flynnosd" | "--out" | "--force" => {
                "flynnos migrate"
            }
            "bridge" | "--from" | "--expires" | "--worker" | "--no-limits" | "--live"
            | "--data" | "--exe" | "--read-only" | "--allow-ops" | "--allow-tools" | "--limit" => {
                "flynnos bridge"
            }
            _ => "flynnos",
        },
        "flynnos-bridge" => "flynnos bridge",
        "flynnos-anchor" => "flynnos-anchor",
        "flynnos-mcp" => "flynnos-mcp",
        "flynnos-periscope" => "flynnos-periscope",
        "flynnos-pin" => "flynnos-pin",
        "flynnos-resolver" => "flynnos-resolver",
        "flynnosd" => match word {
            "install" | "uninstall" | "--user" | "--no-start" => "flynnosd install",
            "export" | "import" | "verify" | "--sha256" | "--despite-checkpoint-failure" => {
                "flynnosd export"
            }
            "grants" | "--scopes" | "--label" | "--all" => "flynnosd grants",
            "owner" | "--recovery" | "--keep-other-passkeys" => "flynnosd owner",
            "secrets" | "--kind" | "--generate" => "flynnosd secrets",
            _ => "flynnosd",
        },
        _ => "helpers",
    }
}

fn settings(id: &str) -> &'static str {
    let mut parts = id.split('.');
    let (file, part) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    match (file, part.trim_end_matches("[]")) {
        ("flynnos", _) => "flynnos",
        ("periscope", _) => "periscope",
        ("resolver", _) => "resolver",
        (_, "store" | "custody") => "flynnosd.store",
        (_, "up" | "target") => "flynnosd.up",
        (_, part) => HOSTS
            .iter()
            .filter(|(k, _, _)| *k == "settings")
            .map(|(_, id, _)| *id)
            .find(|id| id.strip_prefix("flynnosd.") == Some(part))
            .unwrap_or("flynnosd"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn every_section_has_a_home_that_exists_and_every_host_is_used() {
        let things = surface::collect();
        let mut pages: BTreeSet<String> = hosts().iter().map(Item::key).collect();
        assert_eq!(pages.len(), HOSTS.len());
        pages.extend(things.iter().filter(|i| home(i).is_none()).map(Item::key));
        let mut used: BTreeMap<String, usize> = BTreeMap::new();
        for it in &things {
            if let Some((k, id)) = home(it) {
                let key = format!("{k}/{id}");
                assert!(pages.contains(&key), "{}: no page {key}", it.key());
                *used.entry(key).or_default() += 1;
            }
        }
        for h in hosts() {
            assert!(used.contains_key(&h.key()), "{} holds nothing", h.key());
        }
        // fewer, fuller pages is the point of the list
        assert!(pages.len() < 200, "{} pages", pages.len());
        // a host never takes a thing's path, and paths differ without case
        let mut paths = BTreeSet::new();
        for i in things.iter().chain(&hosts()) {
            assert!(paths.insert(i.path().to_lowercase()), "{}", i.path());
        }
    }

    #[test]
    fn a_program_page_holds_no_section_and_takes_no_other_path() {
        let things = surface::collect();
        let programs = items(PROGRAMS);
        for p in &programs {
            let used = things
                .iter()
                .any(|i| home(i).is_some_and(|(k, id)| format!("{k}/{id}") == p.key()));
            assert!(!used, "{} holds sections: list it in HOSTS", p.key());
        }
        let mut paths = BTreeSet::new();
        for i in things.iter().chain(&listed()) {
            assert!(paths.insert(i.path().to_lowercase()), "{}", i.path());
        }
    }

    #[test]
    fn families_are_where_a_reader_looks() {
        for (kind, id, want) in [
            ("cli", "flynnosd secrets add", "flynnosd secrets"),
            ("cli", "flynnosd --kind", "flynnosd secrets"),
            ("cli", "flynnosd --config", "flynnosd"),
            ("cli", "flynnos gen list", "flynnos check"),
            ("cli", "skill-check", "helpers"),
            (
                "config-key",
                "flynnosd.device[].ssh.host",
                "flynnosd.device",
            ),
            ("config-key", "flynnosd.log.level", "flynnosd"),
            ("config-key", "flynnosd.target[].name", "flynnosd.up"),
            ("config-key", "flynnos.plugin", "flynnos"),
            ("status", "bug.fixing", "bug"),
        ] {
            let it = Item::new(kind, id, "", String::new());
            assert_eq!(home(&it).unwrap().1, want, "{id}");
        }
        assert!(home(&Item::new("web-screen", "home", "", String::new())).is_none());
    }
}
