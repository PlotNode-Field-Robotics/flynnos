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
//! nonce_file = "/var/lib/tentacle-act/nonces.json"
//! ```
//!
//! Every other key in the file belongs to the Tentacle and is ignored here.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Default config path.
pub const DEFAULT_PATH: &str = "/etc/tentacle/tentacle.toml";
/// Default nonce store.
pub const DEFAULT_NONCE_FILE: &str = "/var/lib/tentacle-act/nonces.json";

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
    Ok(ActConfig {
        device,
        act_enabled,
        kora_public_key,
        mounts,
        containers: act.containers,
        nonce_file: PathBuf::from(act.nonce_file.unwrap_or_else(|| DEFAULT_NONCE_FILE.into())),
    })
}

/// Load the config from a file, reading the key file from disk.
pub fn load(path: &Path) -> Result<ActConfig, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("config: cannot read: {}", e.kind()))?;
    parse(&text, |p| {
        std::fs::read_to_string(p)
            .map_err(|e| format!("config: cannot read Kora's public key: {}", e.kind()))
    })
}
