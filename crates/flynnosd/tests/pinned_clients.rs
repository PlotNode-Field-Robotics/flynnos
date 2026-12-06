//! The pinned public clients in ci/remote-clients.json (the file the
//! client-metadata background job compares with the published documents)
//! must be valid `[[remote.client]]` entries: same redirect rules, public
//! clients, and the ports a loopback client really uses must match.

use flynnos_auth::{ClientConfig, ScopeSet};
use serde_json::Value;

#[test]
fn pinned_clients_are_valid_remote_clients() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/remote-clients.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let pins = v["clients"].as_array().unwrap();
    assert!(!pins.is_empty());
    for (i, p) in pins.iter().enumerate() {
        let s = |k: &str| {
            p[k].as_str()
                .unwrap_or_else(|| panic!("clients[{i}].{k}"))
                .to_string()
        };
        let redirects: Vec<String> = p["redirect_uris"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            s("token_endpoint_auth_method"),
            "none",
            "public clients only"
        );
        let c = ClientConfig {
            client_id: s("client_id"),
            name: s("name"),
            agent: format!("pin{i}"),
            redirect_uris: redirects.clone(),
            scopes: ScopeSet::read_only(),
            preselect: ScopeSet::read_only(),
            enabled: true,
        };
        c.check().unwrap_or_else(|e| panic!("clients[{i}]: {e}"));
        for r in &redirects {
            assert!(c.redirect_allowed(r), "{r}");
            // a loopback client sends an ephemeral port
            if r.starts_with("http://") {
                let with_port = r.replacen("/callback", "", 1).to_string() + ":53682/callback";
                assert!(c.redirect_allowed(&with_port), "{with_port}");
            }
        }
    }
}
