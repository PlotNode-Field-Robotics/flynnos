//! `flynnos migrate`: today's files become a starting `flynnos.toml`.
//!
//! Reads ARCADE's `flynnosd.toml` and the Mac's PORTAL `flynnos.toml`
//! (either or both), moves each key to its place, and checks that the result
//! resolves. With both given it adds `[machine.arcade]` and `[machine.mac]`
//! so each machine generates only its own file. Comments in the old files do
//! not carry over (the new file starts with its own). Nothing is written
//! here: the caller decides where the text goes.
//!
//! Not read yet (phase 2): ARCADE's `authorized_keys` forced commands, the
//! Claude desktop app's JSON, and the systemd unit.

use crate::model::{Config, Problem, Table, problem};
use toml::Value;

/// The old files' text; either may be missing.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    pub flynnosd: Option<String>,
    pub portal: Option<String>,
}

const MOVED: &[&str] = &[
    "data_dir",
    "log",
    "health",
    "store",
    "remote",
    "ssh",
    "sextant",
    "records",
    "ha_export",
];

pub fn migrate(src: &Sources) -> Result<String, Problem> {
    if src.flynnosd.is_none() && src.portal.is_none() {
        return Err(problem(
            "migrate",
            "nothing to read: give a flynnosd.toml (--flynnosd) or a PORTAL flynnos.toml (--portal)",
        ));
    }
    let mut root = Table::new();
    root.insert(
        "schema".into(),
        Value::Integer(crate::model::SCHEMA_VERSION),
    );
    if let Some(text) = &src.flynnosd {
        flynnosd::config::Config::parse(text)
            .map_err(|e| problem("flynnosd.toml", e.to_string()))?;
        let old: Table = text
            .parse()
            .map_err(|e: toml::de::Error| problem("flynnosd.toml", e.to_string()))?;
        let mut service = Table::new();
        for (k, v) in old {
            match k.as_str() {
                "time_zone" => {
                    let mut h = Table::new();
                    h.insert("time_zone".into(), v);
                    root.insert("home".into(), Value::Table(h));
                }
                "device" => {
                    root.insert("device".into(), v);
                }
                k if MOVED.contains(&k) => {
                    service.insert(k.to_string(), v);
                }
                other => {
                    return Err(problem("flynnosd.toml", format!("unknown key `{other}`")));
                }
            }
        }
        if !service.is_empty() {
            root.insert("service".into(), Value::Table(service));
        }
    }
    if let Some(text) = &src.portal {
        portal_live::config::parse(text, None).map_err(|e| problem("portal flynnos.toml", e))?;
        let old: Table = text
            .parse()
            .map_err(|e: toml::de::Error| problem("portal flynnos.toml", e.to_string()))?;
        for (k, v) in old {
            match k.as_str() {
                "connectors" | "portal" => {
                    root.insert(k, v);
                }
                "schema" | "home" | "service" | "device" | "machine" => {
                    return Err(problem(
                        "portal flynnos.toml",
                        format!("already has `{k}`: this looks like a flynnos.toml already"),
                    ));
                }
                other => {
                    return Err(problem(
                        "portal flynnos.toml",
                        format!("`{other}` has no place in the new file; move it by hand first"),
                    ));
                }
            }
        }
    }
    if src.flynnosd.is_some() && src.portal.is_some() {
        let mut machines = Table::new();
        for (name, comp) in [("arcade", "flynnosd"), ("mac", "portal")] {
            let mut m = Table::new();
            m.insert(
                "runs".into(),
                Value::Array(vec![Value::String(comp.into())]),
            );
            machines.insert(name.into(), Value::Table(m));
        }
        root.insert("machine".into(), Value::Table(machines));
    }
    let body = toml::to_string(&root).map_err(|e| problem("migrate", e.to_string()))?;
    let text = format!(
        "# FlynnOS environment: one file for everything (F-017).\n# Made by `flynnos migrate`. Preview with `flynnos apply --dry-run`.\n# Secrets are named here, never written.\n\n{body}"
    );
    Config::parse(&text)?.check()?;
    Ok(text)
}
