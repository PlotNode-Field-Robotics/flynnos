//! The service's config file and the token file.
//!
//! ```toml
//! interval_s = 60                                   # 30..=3600
//! state_dir = "/var/lib/flynnos/periscope"          # absolute
//! token_file = "/etc/flynnos/secrets/github-readonly"  # absolute; mode 0600 or 0400, ours
//! [repos]
//! "example-org/app" = "core"                        # owner/name = team; 1..=20
//! ```
//!
//! Unknown keys are errors. The config names the token file only; the token
//! itself is read by [`read_token`] and lives in a [`Secret`] that never
//! prints.

use crate::RepoCfg;
use std::fmt;
use std::path::{Path, PathBuf};

pub const INTERVAL_MIN: u64 = 30;
pub const INTERVAL_MAX: u64 = 3600;
pub const MAX_REPOS: usize = 20;
/// The token file is one line; anything larger is not a token.
pub const MAX_TOKEN_FILE: u64 = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub interval_s: u64,
    pub state_dir: PathBuf,
    pub token_file: PathBuf,
    pub repos: Vec<RepoCfg>,
}

/// `owner/name` as GitHub allows it: an owner of letters, digits and inner
/// hyphens (up to 39), a name of letters, digits, `.`, `_`, `-` (up to 100,
/// not `.` or `..`).
pub fn valid_repo(s: &str) -> bool {
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    let owner_ok = !owner.is_empty()
        && owner.len() <= 39
        && !owner.starts_with('-')
        && !owner.ends_with('-')
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name_ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    owner_ok && name_ok
}

/// A team name: letters, digits, `.`, `_`, `-`, up to 32.
pub fn valid_team(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn abs_path(t: &mut toml::Table, key: &str) -> Result<PathBuf, String> {
    match t.remove(key) {
        Some(toml::Value::String(s)) if Path::new(&s).is_absolute() => Ok(PathBuf::from(s)),
        Some(_) => Err(format!("`{key}` must be an absolute path")),
        None => Err(format!("`{key}` is required")),
    }
}

impl Config {
    pub fn parse(src: &str) -> Result<Config, String> {
        let mut t: toml::Table =
            toml::from_str(src).map_err(|e| format!("config is not valid TOML: {e}"))?;
        let interval_s = match t.remove("interval_s") {
            None => 60,
            Some(toml::Value::Integer(n))
                if (INTERVAL_MIN as i64..=INTERVAL_MAX as i64).contains(&n) =>
            {
                n as u64
            }
            Some(_) => {
                return Err(format!(
                    "`interval_s` must be a whole number from {INTERVAL_MIN} to {INTERVAL_MAX}"
                ));
            }
        };
        let state_dir = abs_path(&mut t, "state_dir")?;
        let token_file = abs_path(&mut t, "token_file")?;
        let repos = match t.remove("repos") {
            Some(toml::Value::Table(r)) => r,
            Some(_) => return Err("`[repos]` must be a table of \"owner/name\" = \"team\"".into()),
            None => return Err("`[repos]` is required".into()),
        };
        if repos.is_empty() || repos.len() > MAX_REPOS {
            return Err(format!("`[repos]` must list 1 to {MAX_REPOS} repositories"));
        }
        let mut out: Vec<RepoCfg> = Vec::new();
        for (repo, team) in repos {
            if !valid_repo(&repo) {
                return Err(format!(
                    "repos: {:?} is not an owner/name repository",
                    crate::clean(&repo)
                ));
            }
            if out.iter().any(|c| c.repo.eq_ignore_ascii_case(&repo)) {
                return Err(format!("repos: {repo} is listed twice"));
            }
            match team {
                toml::Value::String(team) if valid_team(&team) => {
                    out.push(RepoCfg::new(&repo, &team));
                }
                _ => {
                    return Err(format!(
                        "repos: the team of {repo} must be a name (letters, digits, . _ -; up to 32)"
                    ));
                }
            }
        }
        if let Some(k) = t.keys().next() {
            return Err(format!("unknown key `{}`", crate::clean(k)));
        }
        Ok(Config {
            interval_s,
            state_dir,
            token_file,
            repos: out,
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read the config file ({:?})", e.kind()))?;
        Config::parse(&text)
    }

    pub fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    pub fn events_file(&self) -> PathBuf {
        self.state_dir.join("events.jsonl")
    }
}

/// A string that never prints: the token. No `Display`; `Debug` is a fixed
/// placeholder.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }
    /// The only way to read it: where it is handed to the network.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<hidden>)")
    }
}

/// Whether a file of this `mode` and owner `uid` may hold the token for the
/// user `me`: nobody else may read or write it (0600 or 0400), and it is
/// ours.
pub fn token_file_ok(mode: u32, uid: u32, me: u32) -> Result<(), String> {
    if mode & 0o177 != 0 {
        return Err(format!(
            "the token file must be mode 0600 or 0400 (it is {:04o})",
            mode & 0o7777
        ));
    }
    if uid != me {
        return Err("the token file must belong to the user running the service".into());
    }
    Ok(())
}

/// The token text checked: one line of visible ASCII, no spaces (so it can
/// never break a header). The error never quotes it.
pub fn token_from_text(text: &str) -> Result<Secret, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("the token file is empty".into());
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the token file holds more than one token-shaped line".into());
    }
    Ok(Secret::new(t))
}

/// Read the token file after checking its owner and mode.
pub fn read_token(path: &Path) -> Result<Secret, String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path)
        .map_err(|e| format!("cannot read the token file ({:?})", e.kind()))?;
    if !m.is_file() {
        return Err("the token file is not a regular file".into());
    }
    if m.len() > MAX_TOKEN_FILE {
        return Err("the token file is too large".into());
    }
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    token_file_ok(m.mode(), m.uid(), me)?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the token file ({:?})", e.kind()))?;
    token_from_text(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
interval_s = 120
state_dir = "/var/lib/flynnos/periscope"
token_file = "/etc/flynnos/secrets/github-readonly"
[repos]
"example-org/app" = "core"
"example-org/lab.site" = "lab"
"#;

    #[test]
    fn a_good_config_parses() {
        let c = Config::parse(OK).unwrap();
        assert_eq!(c.interval_s, 120);
        assert_eq!(c.state_dir, PathBuf::from("/var/lib/flynnos/periscope"));
        assert_eq!(
            c.repos,
            vec![
                RepoCfg::new("example-org/app", "core"),
                RepoCfg::new("example-org/lab.site", "lab"),
            ]
        );
        assert_eq!(
            c.state_file(),
            PathBuf::from("/var/lib/flynnos/periscope/state.json")
        );
        // interval_s defaults to 60
        let d = Config::parse(&OK.replace("interval_s = 120\n", "")).unwrap();
        assert_eq!(d.interval_s, 60);
    }

    #[test]
    fn bad_configs_are_refused() {
        let bad = [
            OK.replace("120", "29"),
            OK.replace("120", "3601"),
            OK.replace("120", "\"60\""),
            OK.replace("\"/var/lib/flynnos/periscope\"", "\"var/periscope\""),
            OK.replace("\"/etc/flynnos/secrets/github-readonly\"", "\"token\""),
            OK.replace("token_file", "token"),
            OK.replace("interval_s = 120", "interval_s = 120\nextra = 1"),
            OK.replace("\"example-org/app\"", "\"no-slash\""),
            OK.replace("\"example-org/app\"", "\"-bad/app\""),
            OK.replace("\"example-org/app\"", "\"a/b/c\""),
            OK.replace("\"example-org/app\"", "\"example-org/..\""),
            OK.replace("\"core\"", "\"has space\""),
            OK.replace("\"core\"", "3"),
            OK.replace("\"example-org/lab.site\"", "\"Example-Org/App\""),
            "state_dir = \"/x\"\ntoken_file = \"/y\"\n[repos]\n".to_string(),
            "state_dir = \"/x\"\ntoken_file = \"/y\"\n".to_string(),
            "not toml [".to_string(),
        ];
        for b in &bad {
            assert!(Config::parse(b).is_err(), "accepted: {b}");
        }
        let many: String = (0..21).map(|i| format!("\"o/r{i}\" = \"t\"\n")).collect();
        let text = format!("state_dir = \"/x\"\ntoken_file = \"/y\"\n[repos]\n{many}");
        assert!(Config::parse(&text).is_err());
    }

    #[test]
    fn repo_and_team_names() {
        assert!(valid_repo("example/app"));
        assert!(valid_repo("a-b/c_d.e"));
        for r in [
            "", "/", "a/", "/b", "a-/b", "a/b c", "a/b?x=1", "a/b#c", "a/.",
        ] {
            assert!(!valid_repo(r), "{r}");
        }
        assert!(valid_team("core"));
        assert!(!valid_team(""));
        assert!(!valid_team(&"x".repeat(33)));
    }

    #[test]
    fn the_token_file_must_be_private_and_ours() {
        assert!(token_file_ok(0o100600, 7, 7).is_ok());
        assert!(token_file_ok(0o100400, 7, 7).is_ok());
        assert!(token_file_ok(0o100644, 7, 7).is_err());
        assert!(token_file_ok(0o100640, 7, 7).is_err());
        assert!(token_file_ok(0o100700, 7, 7).is_err());
        assert!(token_file_ok(0o100600, 8, 7).is_err());
    }

    #[test]
    fn token_text_is_one_word_and_never_quoted() {
        assert_eq!(
            token_from_text("tok-SYNTHETIC\n").unwrap().expose(),
            "tok-SYNTHETIC"
        );
        assert!(token_from_text("  \n").is_err());
        let e = token_from_text("tok-SYNTHETIC\nother").unwrap_err();
        assert!(!e.contains("SYNTHETIC"), "{e}");
        let s = Secret::new("tok-SYNTHETIC");
        assert!(!format!("{s:?}").contains("SYNTHETIC"));
    }

    #[test]
    fn a_real_token_file_is_read_only_when_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("periscope-tok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("token");
        std::fs::write(&f, "tok-SYNTHETIC\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = read_token(&f).unwrap_err();
        assert!(e.contains("0600") && !e.contains("SYNTHETIC"), "{e}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_token(&f).unwrap().expose(), "tok-SYNTHETIC");
        assert!(read_token(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
