//! The parts of `/etc/tentacle/tentacle.toml` this helper reads:
//!
//! ```toml
//! device = "DV-0"
//! act    = "disabled"          # "enabled" is needed before anything runs
//!
//! [kora]
//! public_key_file = "/etc/tentacle/kora.pub"   # 64 hex characters
//!
//! [act_helper]                 # `act` itself is the on/off switch above
//! mounts     = ["/mnt"]         # mount points must lie at or under one of these
//! containers = ["sonarr"]       # the only container names accepted
//! units      = ["sonarr.service"]  # the only units start/stop/restart may touch
//! nonce_file = "/var/lib/tentacle-act/nonces.json"   # must be under /var/lib/tentacle-act
//! ```
//!
//! Every other key in the file belongs to the Tentacle and is ignored here.
//!
//! The path is fixed ([`DEFAULT_PATH`]); there is no option to name
//! another one, so whoever starts the helper cannot hand it their own
//! config, key or nonce file. The config and Kora's key are only believed
//! when root owns them, nobody else can write them, and the same holds
//! for every directory above them (see [`crate::secure`]).

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Default config path.
pub const DEFAULT_PATH: &str = "/etc/tentacle/tentacle.toml";
/// Default nonce store.
pub const DEFAULT_NONCE_FILE: &str = "/var/lib/tentacle-act/nonces.json";
/// The nonce store must live in this directory.
pub const NONCE_DIR: &str = "/var/lib/tentacle-act";

/// The checked config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActConfig {
    /// This device's FlynnOS id.
    pub device: String,
    /// `act = "enabled"`.
    pub act_enabled: bool,
    /// Kora's pinned ed25519 public key.
    pub kora_public_key: [u8; 32],
    /// Allowed mount point roots (`[act_helper] mounts`) (absolute, normalised).
    pub mounts: Vec<String>,
    /// Allowed container names.
    pub containers: Vec<String>,
    /// Units `start_unit`, `stop_unit`, `restart_unit`, `reset_failed_unit`
    /// and `pause:unit` may touch (never one of [`crate::allow::DENIED_UNITS`]).
    pub units: Vec<String>,
    /// Where the used nonces are kept.
    pub nonce_file: PathBuf,
}

impl ActConfig {
    /// Is acting enabled?
    pub fn enabled(&self) -> bool {
        self.act_enabled
    }
}

#[derive(Deserialize)]
struct Raw {
    device: Option<String>,
    #[serde(default)]
    act: Option<String>,
    #[serde(default)]
    kora: RawKora,
    #[serde(default)]
    act_helper: RawAct,
}

#[derive(Deserialize, Default)]
struct RawKora {
    public_key_file: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
struct RawAct {
    #[serde(default)]
    mounts: Vec<String>,
    #[serde(default)]
    containers: Vec<String>,
    #[serde(default)]
    units: Vec<String>,
    nonce_file: Option<String>,
}

/// Parse config text. `read_key` reads the public key file (tests pass the
/// text directly).
pub fn parse(
    text: &str,
    read_key: impl Fn(&Path) -> Result<String, String>,
) -> Result<ActConfig, String> {
    let raw: Raw = toml::from_str(text).map_err(|e| format!("config: {e}"))?;
    let act = raw.act_helper;
    let device = raw.device.ok_or("config: device is missing")?;
    if device.is_empty() || !kora_core::wire::safe_arg(&device) {
        return Err("config: device is not a plain id".into());
    }
    let act_enabled = raw.act.as_deref() == Some("enabled");
    let key_path = raw
        .kora
        .public_key_file
        .ok_or("config: [kora] public_key_file is missing")?;
    let key_text = read_key(Path::new(&key_path))?;
    let kora_public_key = crate::hex::public_key(&key_text)
        .ok_or("config: Kora's public key file must hold 64 hex characters")?;
    let mut mounts = Vec::new();
    for m in act.mounts {
        let n = crate::allow::normal_path(&m)
            .ok_or_else(|| format!("config: mount root {m:?} is not a plain absolute path"))?;
        if n == "/" {
            return Err("config: \"/\" is not an allowed mount root".into());
        }
        mounts.push(n);
    }
    for c in &act.containers {
        if !crate::allow::container_name_ok(c) {
            return Err(format!("config: container name {c:?} is not allowed"));
        }
    }
    for u in &act.units {
        if !crate::allow::unit_ok(u) {
            return Err(format!("config: unit name {u:?} is not allowed"));
        }
        if crate::allow::unit_denied(u) {
            return Err(format!(
                "config: unit {u:?} may never be touched by the helper"
            ));
        }
    }
    let nonce = act.nonce_file.unwrap_or_else(|| DEFAULT_NONCE_FILE.into());
    let nonce_ok = crate::allow::normal_path(&nonce).is_some_and(|n| {
        n == nonce
            && n.strip_prefix(NONCE_DIR)
                .is_some_and(|r| r.starts_with('/') && r.len() > 1)
    });
    if !nonce_ok {
        return Err(format!(
            "config: nonce_file must be a plain path under {NONCE_DIR}"
        ));
    }
    Ok(ActConfig {
        device,
        act_enabled,
        kora_public_key,
        mounts,
        containers: act.containers,
        units: act.units,
        nonce_file: PathBuf::from(nonce),
    })
}

/// Load the config and Kora's key, believing each only if `owner` (root
/// in production) owns it and nobody else can write it or a directory
/// above it. `stop_at` ends the walk up the directories (tests only).
pub fn load_checked(path: &Path, owner: u32, stop_at: Option<&Path>) -> Result<ActConfig, String> {
    let text =
        crate::secure::read_checked(path, owner, stop_at).map_err(|e| format!("config: {e}"))?;
    parse(&text, |p| {
        crate::secure::read_checked(p, owner, stop_at)
            .map_err(|e| format!("config: Kora's public key: {e}"))
    })
}

/// Load the fixed config as the helper does: root-owned files only.
pub fn load() -> Result<ActConfig, String> {
    load_checked(Path::new(DEFAULT_PATH), 0, None)
}
