//! Identity from the SSH key (orientation Stage 6, FT-187).
//!
//! With `ExposeAuthInfo yes` in sshd, a session's environment has
//! `SSH_USER_AUTH`: the path of a file listing the methods that signed the
//! user in, one per line (`publickey ssh-ed25519 AAAA…`). The SSH client
//! (`flynnos-mcp --data …`, started by the forced command) reads the key,
//! sends its fingerprint (`SHA256:…`, as `ssh-keygen -l` prints it) in its
//! hello, and the service maps it to an agent with `[sextant].ssh_keys`.
//!
//! `[sextant].ssh_identity` says what a mismatch does:
//! - `off`: the forced command's `--agent` decides, the key is not looked at;
//! - `warn` (default): the key's agent wins when the key is listed; an
//!   unlisted key or a disagreeing `--agent` is served as `--agent` says, and
//!   flagged in `brief`'s `actor` and the log;
//! - `enforce`: an unlisted key, a missing key on the SSH door, or a
//!   disagreeing `--agent` is refused at the hello with a clear message.
//!
//! Honest limit: the hello comes over a socket only the service's own user
//! can open, and that user also owns `authorized_keys`. This catches a copied
//! or mislabelled key line and a wrong app config; it does not stop the
//! service user itself.

use std::path::Path;

/// The longest auth-info file read (a handful of lines in practice).
const MAX_AUTH_FILE: u64 = 64 * 1024;

/// How a key's identity is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyMode {
    Off,
    #[default]
    Warn,
    Enforce,
}

impl KeyMode {
    pub fn parse(s: &str) -> Option<KeyMode> {
        match s {
            "off" => Some(KeyMode::Off),
            "warn" => Some(KeyMode::Warn),
            "enforce" => Some(KeyMode::Enforce),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            KeyMode::Off => "off",
            KeyMode::Warn => "warn",
            KeyMode::Enforce => "enforce",
        }
    }
}

/// What the key check found, shown in `brief`'s `actor.key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCheck {
    /// The key is listed for this agent.
    Match,
    /// The key is listed for another agent than `--agent` (warn mode served
    /// the key's agent).
    Mismatch,
    /// The key is not in `[sextant].ssh_keys`.
    Unlisted,
    /// An SSH client sent no key (no `ExposeAuthInfo`, or an old client).
    Missing,
    /// Not checked (mode off, or not the SSH door).
    Unchecked,
}

impl KeyCheck {
    pub fn as_str(self) -> &'static str {
        match self {
            KeyCheck::Match => "match",
            KeyCheck::Mismatch => "mismatch",
            KeyCheck::Unlisted => "unlisted",
            KeyCheck::Missing => "missing",
            KeyCheck::Unchecked => "unchecked",
        }
    }
}

/// A fingerprint as `ssh-keygen -l -E sha256` prints it: `SHA256:` and 43
/// characters of unpadded standard base64.
pub fn valid_fp(s: &str) -> bool {
    s.strip_prefix("SHA256:").is_some_and(|b| {
        b.len() == 43
            && b.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
    })
}

/// The fingerprint of a public key blob (the base64 field of a key line).
pub fn fingerprint_of_blob(b64: &str) -> Option<String> {
    let blob = flynnos_sextant::b64::decode(b64)?;
    if blob.is_empty() {
        return None;
    }
    let digest = disc_sha256::sha256(&blob);
    let enc = flynnos_sextant::b64::encode(&digest);
    Some(format!("SHA256:{}", enc.trim_end_matches('=')))
}

/// The key type written inside a public key blob (`ssh-ed25519`, ...): the
/// first length-prefixed string of the decoded base64 field.
pub fn blob_key_type(b64: &str) -> Option<String> {
    let blob = flynnos_sextant::b64::decode(b64)?;
    let len = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    let t = blob.get(4..4usize.checked_add(len)?)?;
    std::str::from_utf8(t).ok().map(str::to_string)
}

/// The one public key in an auth-info file's text. `Err` when there is none,
/// a line does not parse, or two different keys signed in.
pub fn fp_from_auth_info(text: &str) -> Result<String, String> {
    let mut found: Option<String> = None;
    for line in text.lines() {
        let mut parts = line.split_ascii_whitespace();
        if parts.next() != Some("publickey") {
            continue;
        }
        let (Some(kind), Some(blob)) = (parts.next(), parts.next()) else {
            return Err("a publickey line has no key".into());
        };
        if kind.contains("-cert-") {
            return Err("signed in with an SSH certificate; list plain keys (certificates are not supported here)".into());
        }
        let fp = fingerprint_of_blob(blob).ok_or("a publickey line's key is not base64")?;
        match &found {
            Some(f) if *f != fp => return Err("more than one key signed in".into()),
            _ => found = Some(fp),
        }
    }
    found.ok_or_else(|| "no publickey line".into())
}

/// The key this SSH session signed in with, from `SSH_USER_AUTH`. `None`
/// when the variable is unset (sshd without `ExposeAuthInfo`, or not SSH).
pub fn key_fp_from_env() -> Option<Result<String, String>> {
    let path = std::env::var_os("SSH_USER_AUTH").filter(|p| !p.is_empty())?;
    Some(read_auth_file(Path::new(&path)))
}

fn read_auth_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| format!("SSH_USER_AUTH: {e}"))?;
    let mut text = String::new();
    f.take(MAX_AUTH_FILE)
        .read_to_string(&mut text)
        .map_err(|e| format!("SSH_USER_AUTH: {e}"))?;
    fp_from_auth_info(&text)
}

/// The owner's key table and mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyTable {
    pub mode: KeyMode,
    /// `(agent, fingerprint)`, one key per surface.
    pub keys: Vec<(String, String)>,
}

/// The outcome for one SSH client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyDecision {
    /// The agent the client is served as.
    pub agent: Option<String>,
    pub check: KeyCheck,
}

impl KeyTable {
    /// The agent a fingerprint is listed for.
    pub fn agent_of(&self, fp: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(_, f)| f == fp)
            .map(|(a, _)| a.as_str())
    }

    /// Decide who an SSH client is. `claimed` is its `--agent`, `fp` the key
    /// it signed in with. A `--human flynn` client matches only a key listed
    /// as `flynn`, and such a key matches only a `--human` client: a key never
    /// turns an agent into Flynn. `Err` carries the refusal text (enforce
    /// mode only).
    pub fn decide(
        &self,
        claimed: Option<&str>,
        fp: Option<&str>,
        human: bool,
    ) -> Result<KeyDecision, String> {
        let keep = |check| {
            Ok(KeyDecision {
                agent: claimed.map(str::to_string),
                check,
            })
        };
        if self.mode == KeyMode::Off {
            return keep(KeyCheck::Unchecked);
        }
        let enforce = self.mode == KeyMode::Enforce;
        let Some(fp) = fp else {
            if enforce {
                return Err("this SSH door needs the key you signed in with (sshd ExposeAuthInfo yes), and none arrived; run `flynnosctl bridge doctor`".into());
            }
            return keep(KeyCheck::Missing);
        };
        let short = short_fp(fp);
        let human_name = crate::cli::HUMAN_NAME;
        match self.agent_of(fp) {
            None if enforce => Err(format!(
                "key {short} is not listed in [sextant].ssh_keys; add it for this surface with flynnos apply"
            )),
            None => keep(KeyCheck::Unlisted),
            // the human door: only a key listed as flynn, and only for a
            // --human client (a key never makes an agent into Flynn)
            Some(a) if human && a == human_name => keep(KeyCheck::Match),
            Some(a) if human || a == human_name => {
                if enforce {
                    return Err(format!(
                        "key {short} is listed for {a}; --human needs a key listed as {human_name}, and that key works only with --human"
                    ));
                }
                keep(KeyCheck::Mismatch)
            }
            Some(a) if claimed.is_none_or(|c| c == a) => Ok(KeyDecision {
                agent: Some(a.to_string()),
                check: KeyCheck::Match,
            }),
            Some(a) if enforce => Err(format!(
                "key {short} belongs to {a}, but this client says --agent {}; fix the app's config (one key per surface)",
                claimed.unwrap_or_default()
            )),
            // warn: the key is the stronger evidence
            Some(a) => Ok(KeyDecision {
                agent: Some(a.to_string()),
                check: KeyCheck::Mismatch,
            }),
        }
    }
}

/// `SHA256:` and the first 8 characters: enough to tell keys apart in text.
pub fn short_fp(fp: &str) -> String {
    fp.chars().take(15).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // A synthetic ed25519 blob: the type string and 32 fixed bytes.
    fn blob(n: u8) -> String {
        let mut b = Vec::new();
        b.extend_from_slice(&11u32.to_be_bytes());
        b.extend_from_slice(b"ssh-ed25519");
        b.extend_from_slice(&32u32.to_be_bytes());
        b.extend_from_slice(&[n; 32]);
        flynnos_sextant::b64::encode(&b)
    }

    fn table(mode: KeyMode) -> (KeyTable, String, String) {
        let a = fingerprint_of_blob(&blob(1)).unwrap();
        let b = fingerprint_of_blob(&blob(2)).unwrap();
        (
            KeyTable {
                mode,
                keys: vec![("desk-a".into(), a.clone()), ("code".into(), b.clone())],
            },
            a,
            b,
        )
    }

    #[test]
    fn fingerprint_has_the_ssh_keygen_shape() {
        let fp = fingerprint_of_blob(&blob(1)).unwrap();
        assert!(valid_fp(&fp), "{fp}");
        assert_ne!(fp, fingerprint_of_blob(&blob(2)).unwrap());
        assert!(!valid_fp("SHA256:short"));
        assert!(!valid_fp("MD5:aa"));
        assert!(fingerprint_of_blob("!!!").is_none());
    }

    #[test]
    fn known_vector_matches_ssh_keygen() {
        // sha256("abc") = ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0 (base64, unpadded)
        let fp = fingerprint_of_blob(&flynnos_sextant::b64::encode(b"abc")).unwrap();
        assert_eq!(fp, "SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0");
    }

    #[test]
    fn auth_info_file_parsing() {
        let k = blob(3);
        let fp = fingerprint_of_blob(&k).unwrap();
        assert_eq!(
            fp_from_auth_info(&format!("publickey ssh-ed25519 {k}\n")).unwrap(),
            fp
        );
        // the same key twice is fine; another method's line is skipped
        let two =
            format!("keyboard-interactive\npublickey ssh-ed25519 {k}\npublickey ssh-ed25519 {k}\n");
        assert_eq!(fp_from_auth_info(&two).unwrap(), fp);
        let mixed = format!(
            "publickey ssh-ed25519 {k}\npublickey ssh-ed25519 {}\n",
            blob(4)
        );
        assert!(fp_from_auth_info(&mixed).is_err());
        assert!(fp_from_auth_info("").is_err());
        assert!(fp_from_auth_info("publickey ssh-ed25519\n").is_err());
        assert!(fp_from_auth_info("publickey ssh-ed25519 ***\n").is_err());
        let cert = format!("publickey ssh-ed25519-cert-v01@openssh.com {k}\n");
        assert!(
            fp_from_auth_info(&cert)
                .unwrap_err()
                .contains("certificate")
        );
    }

    #[test]
    fn auth_file_is_read_from_disk() {
        let dir = std::env::temp_dir().join(format!("keyid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("auth");
        std::fs::write(&p, format!("publickey ssh-ed25519 {}\n", blob(5))).unwrap();
        assert_eq!(
            read_auth_file(&p).unwrap(),
            fingerprint_of_blob(&blob(5)).unwrap()
        );
        assert!(read_auth_file(&dir.join("none")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn off_never_looks_at_the_key() {
        let (t, a, _) = table(KeyMode::Off);
        let d = t.decide(Some("code"), Some(&a), false).unwrap();
        assert_eq!(d.agent.as_deref(), Some("code"));
        assert_eq!(d.check, KeyCheck::Unchecked);
    }

    #[test]
    fn warn_serves_the_key_and_flags_problems() {
        let (t, a, b) = table(KeyMode::Warn);
        let ok = t.decide(Some("desk-a"), Some(&a), false).unwrap();
        assert_eq!(
            (ok.agent.as_deref(), ok.check),
            (Some("desk-a"), KeyCheck::Match)
        );
        // no --agent: the key names the agent
        let bare = t.decide(None, Some(&b), false).unwrap();
        assert_eq!(
            (bare.agent.as_deref(), bare.check),
            (Some("code"), KeyCheck::Match)
        );
        // a desk-a key in a client saying code: served as desk-a, flagged
        let mm = t.decide(Some("code"), Some(&a), false).unwrap();
        assert_eq!(
            (mm.agent.as_deref(), mm.check),
            (Some("desk-a"), KeyCheck::Mismatch)
        );
        let other = fingerprint_of_blob(&blob(9)).unwrap();
        let un = t.decide(Some("code"), Some(&other), false).unwrap();
        assert_eq!(
            (un.agent.as_deref(), un.check),
            (Some("code"), KeyCheck::Unlisted)
        );
        let none = t.decide(Some("code"), None, false).unwrap();
        assert_eq!(none.check, KeyCheck::Missing);
        // a listed agent key never turns a human client into that agent
        let h = t.decide(Some("flynn"), Some(&a), true).unwrap();
        assert_eq!(
            (h.agent.as_deref(), h.check),
            (Some("flynn"), KeyCheck::Mismatch)
        );
    }

    #[test]
    fn the_human_key_works_only_for_the_human_client() {
        let (mut t, _, _) = table(KeyMode::Enforce);
        let f = fingerprint_of_blob(&blob(7)).unwrap();
        t.keys.push(("flynn".into(), f.clone()));
        let h = t.decide(Some("flynn"), Some(&f), true).unwrap();
        assert_eq!(
            (h.agent.as_deref(), h.check),
            (Some("flynn"), KeyCheck::Match)
        );
        // an agent client on Flynn's key is refused, and in warn it stays the agent
        assert!(t.decide(Some("code"), Some(&f), false).is_err());
        assert!(t.decide(None, Some(&f), false).is_err());
        t.mode = KeyMode::Warn;
        let w = t.decide(None, Some(&f), false).unwrap();
        assert_eq!((w.agent, w.check), (None, KeyCheck::Mismatch));
    }

    #[test]
    fn enforce_refuses_with_clear_words() {
        let (t, a, _) = table(KeyMode::Enforce);
        assert_eq!(
            t.decide(Some("desk-a"), Some(&a), false).unwrap().check,
            KeyCheck::Match
        );
        let e = t.decide(Some("code"), Some(&a), false).unwrap_err();
        assert!(
            e.contains("belongs to desk-a") && e.contains("--agent code"),
            "{e}"
        );
        let other = fingerprint_of_blob(&blob(9)).unwrap();
        let e = t.decide(Some("code"), Some(&other), false).unwrap_err();
        assert!(e.contains("not listed"), "{e}");
        assert!(
            t.decide(Some("code"), None, false)
                .unwrap_err()
                .contains("ExposeAuthInfo")
        );
        assert!(t.decide(Some("flynn"), Some(&a), true).is_err());
    }

    #[test]
    fn modes_round_trip() {
        for m in [KeyMode::Off, KeyMode::Warn, KeyMode::Enforce] {
            assert_eq!(KeyMode::parse(m.as_str()), Some(m));
        }
        assert_eq!(KeyMode::parse("on"), None);
        assert_eq!(KeyMode::default(), KeyMode::Warn);
    }
}
