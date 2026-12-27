//! `[plugin]` in `flynnos.toml` (with `[machine.NAME.plugin]` laid over it):
//! where the rendered plugin's connector points. The key used to live in the
//! nightly copy's `[copy]` section, which is gone (FT-1784).

use crate::plugin::connector_url_ok;
use toml::{Table, Value};

/// The section's one key.
pub const URL_KEY: &str = "plugin_connector_url";

/// Why a `[plugin]` section was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The key the error is about.
    pub key: String,
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Check a `[plugin]` table and give its connector URL, empty when unset:
/// nothing is hard-coded, and a render without it is refused.
pub fn parse(t: &Table) -> Result<String, ConfigError> {
    let mut url = String::new();
    for (k, v) in t {
        let refuse = |message: String| ConfigError {
            key: k.clone(),
            message,
        };
        if k != URL_KEY {
            return Err(refuse(format!("unknown key `plugin.{k}`")));
        }
        url = match v.as_str() {
            Some(u) if u.is_empty() || connector_url_ok(u) => u.into(),
            _ => {
                return Err(refuse(format!(
                    "`plugin.{k}` must be empty or an https URL (plain host, optional port and path, no query)"
                )));
            }
        };
    }
    Ok(url)
}

/// The connector URL out of a whole `flynnos.toml`, for `machine` when given.
/// A URL left in the retired `[copy]` section is not used; it is named, so the
/// render does not just say "not set".
pub fn from_flynnos_toml(text: &str, machine: Option<&str>) -> Result<String, String> {
    let root: Table = text
        .parse()
        .map_err(|_| "the config file is not valid TOML".to_string())?;
    let overlay = machine
        .and_then(|m| root.get("machine")?.get(m))
        .and_then(Value::as_table);
    let mut merged = Table::new();
    for t in [Some(&root), overlay].into_iter().flatten() {
        match t.get("plugin") {
            Some(Value::Table(p)) => merged.extend(p.clone()),
            Some(_) => return Err("`plugin` must be a table".into()),
            None => {}
        }
    }
    let url = parse(&merged).map_err(|e| e.to_string())?;
    let left_behind = [Some(&root), overlay]
        .into_iter()
        .flatten()
        .any(|t| t.get("copy").is_some_and(|c| c.get(URL_KEY).is_some()));
    if url.is_empty() && left_behind {
        return Err(format!(
            "`copy.{URL_KEY}` is no longer read: move it to the [plugin] section"
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Table {
        s.parse().unwrap()
    }

    #[test]
    fn the_plugin_connector_url_is_checked_and_never_defaulted() {
        assert_eq!(parse(&Table::new()).unwrap(), "");
        for ok in [
            "https://mcp.example.test",
            "https://mcp.example.test/",
            "https://mcp.example.test:8443/mcp",
        ] {
            let u = parse(&t(&format!("plugin_connector_url = \"{ok}\""))).unwrap();
            assert_eq!(u, ok);
        }
        for bad in [
            "http://mcp.example.test",
            "https://",
            "https://user@mcp.example.test",
            "https://mcp.example.test/?a=b",
            "https://mcp.example.test/#x",
            "https://mcp.example.test/../x",
            "https://mcp.example.test:port",
            "https://-a.example.test",
            "https://a b.example.test",
            "mcp.example.test",
        ] {
            assert!(
                parse(&t(&format!("plugin_connector_url = \"{bad}\""))).is_err(),
                "{bad}"
            );
        }
        assert!(parse(&t("plugin_connector_url = 0.5")).is_err());
        assert_eq!(parse(&t("nope = 1")).unwrap_err().key, "nope");
    }

    #[test]
    fn the_machine_section_is_laid_over_the_base() {
        let text = "schema = 1\n[plugin]\nplugin_connector_url = \"https://a.example.test\"\n[machine.arcade.plugin]\nplugin_connector_url = \"https://b.example.test:8443\"\n";
        let url = |m| from_flynnos_toml(text, m).unwrap();
        assert_eq!(url(None), "https://a.example.test");
        assert_eq!(url(Some("mac")), "https://a.example.test");
        assert_eq!(url(Some("arcade")), "https://b.example.test:8443");
        assert_eq!(from_flynnos_toml("schema = 1", None).unwrap(), "");
    }

    #[test]
    fn a_url_left_in_the_retired_copy_section_is_named_not_used() {
        let old = "[copy]\nmode = \"write\"\nplugin_connector_url = \"https://a.example.test\"\n";
        let e = from_flynnos_toml(old, None).unwrap_err();
        assert!(e.contains("move it to the [plugin] section"), "{e}");
        // once moved, or never there, a leftover [copy] does not matter
        let moved = format!("{old}[plugin]\nplugin_connector_url = \"https://b.example.test\"\n");
        assert_eq!(
            from_flynnos_toml(&moved, None).unwrap(),
            "https://b.example.test"
        );
        assert_eq!(
            from_flynnos_toml("[copy]\nmode = \"write\"", None).unwrap(),
            ""
        );
    }
}
