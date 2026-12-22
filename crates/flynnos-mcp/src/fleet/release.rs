//! Versions and the trust checks for one Tentacle release (brief req 1).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The repository releases come from.
pub const REPO_DEFAULT: &str = "PlotNode-Field-Robotics/flynnos";
/// The workflow that builds and attests a release.
pub const WORKFLOW: &str = ".github/workflows/tentacle-release.yml";
/// The two Linux targets a release carries that this updater installs.
pub const TARGETS: [&str; 2] = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"];
/// The Apple Silicon Mac build the same workflow makes (FT-1380). Checked
/// apart from the Linux targets: a release without it, or with a Mac build
/// that does not verify, never stops the Linux devices.
pub const MAC_TARGET: &str = "aarch64-apple-darwin";
/// The Mac installer in the repository.
pub const MAC_INSTALL_SH_PATH: &str = "crates/tentacle/dist/macos/install.sh";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// `1.2.3`, three plain numbers and nothing else.
    pub fn parse(s: &str) -> Option<Version> {
        let mut it = s.split('.');
        let mut n = || -> Option<u32> {
            let p = it.next()?;
            if p.is_empty() || p.len() > 6 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(n()?, n()?, n()?);
        it.next().is_none().then_some(v)
    }

    pub fn tag(&self) -> String {
        format!("tentacle-v{self}")
    }

    /// `tentacle-v0.3.21` to its version.
    pub fn from_tag(tag: &str) -> Option<Version> {
        Version::parse(tag.strip_prefix("tentacle-v")?)
    }

    pub fn tarball(&self, target: &str) -> String {
        format!("tentacle-{self}-{target}.tar.gz")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The newest release among tag names (anything that is not
/// `tentacle-vX.Y.Z` is ignored), and the one just below it.
pub fn newest_two(tags: &[String]) -> (Option<Version>, Option<Version>) {
    let mut v: Vec<Version> = tags.iter().filter_map(|t| Version::from_tag(t)).collect();
    v.sort();
    v.dedup();
    let newest = v.pop();
    (newest, v.pop())
}

/// Hex of a SHA-256.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&disc_sha256::sha256(data))
}

/// `SHA256SUMS`: one `<64 hex>  <file>` line per file. Returns file to hash.
/// Anything else, or a file named twice, is refused.
pub fn parse_sums(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some((h, f)) = line.split_once("  ") else {
            return Err(format!("SHA256SUMS: bad line {line:?}"));
        };
        let ok = h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let name_ok = !f.is_empty()
            && f.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        if !ok || !name_ok {
            return Err("SHA256SUMS: a line is not `<64 hex>  <file>`".into());
        }
        if out.insert(f.to_owned(), h.to_owned()).is_some() {
            return Err(format!("SHA256SUMS names {f} twice"));
        }
    }
    Ok(out)
}

/// What the updater needs from GitHub. The real one runs `gh`.
pub trait Github {
    /// Tag names of the published releases.
    fn release_tags(&self) -> Result<Vec<String>, String>;
    /// The commit (40 hex) the tag points at right now.
    fn resolve_tag(&self, tag: &str) -> Result<String, String>;
    /// Is this commit on `main`?
    fn tag_on_main(&self, sha: &str) -> Result<bool, String>;
    /// Download release assets into `dir`.
    fn download(&self, tag: &str, names: &[String], dir: &Path) -> Result<(), String>;
    /// `gh attestation verify` for a file built by the release workflow from
    /// this tag and exactly this commit (`--source-digest`).
    fn attest(&self, file: &Path, tag: &str, sha: &str) -> Result<(), String>;
    /// A repository file as it is at this commit.
    fn file_at_tag(&self, sha: &str, path: &str) -> Result<Vec<u8>, String>;
    /// One member of a tarball.
    fn tar_member(&self, tarball: &Path, member: &str) -> Result<Vec<u8>, String>;
    /// First lines of the commit messages after `from` up to `to`.
    fn commit_subjects(&self, from: &str, to: &str) -> Result<Vec<String>, String>;
}

/// A release that passed every check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    pub version: Version,
    /// target to the tarball's sha256.
    pub sha: BTreeMap<String, String>,
    /// sha256 of `dist/install.sh`, the same in the tarball and in git at the tag.
    pub install_sh: String,
    pub dir: PathBuf,
    /// The checked Mac build, or the plain reason there is none to install.
    pub mac: Result<MacPin, String>,
    /// The Mac files were read and do not check out ([`Refused::bad_files`]).
    pub mac_bad_files: bool,
    /// The Home Assistant app version paired with this release: `version:` in
    /// `addons/tentacle/config.yaml` at the tag's commit (the app bundles the
    /// Tentacle built from that commit, FT-1287). The plain reason when it
    /// cannot be read.
    pub app: Result<String, String>,
}

/// What a Mac install is pinned to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacPin {
    /// sha256 of the Mac tarball.
    pub sha: String,
    /// sha256 of `dist/macos/install.sh`, the same in the tarball and in git at the tag.
    pub install_sh: String,
}

/// The Mac build, with the same checks as the Linux ones: attestation, the
/// checksum line, and the installer pinned to the file at the tag. It is
/// downloaded into its own folder so nothing the Linux checks read is touched.
fn verify_mac(
    gh: &dyn Github,
    v: Version,
    commit: &str,
    sums: &BTreeMap<String, String>,
    work: &Path,
) -> Result<MacPin, Refused> {
    let tag = v.tag();
    let n = v.tarball(MAC_TARGET);
    let want = sums
        .get(&n)
        .ok_or_else(|| format!("SHA256SUMS has no line for {n}: {tag} has no Mac build"))?;
    let dir = work.join("mac");
    std::fs::create_dir_all(&dir).map_err(|e| format!("work dir: {e}"))?;
    gh.download(&tag, std::slice::from_ref(&n), &dir)
        .map_err(|e| format!("download of {n} failed: {e}"))?;
    let file = dir.join(&n);
    gh.attest(&file, &tag, commit)
        .map_err(|e| format!("attestation of {n} refused: {e}"))?;
    let bytes = std::fs::read(&file).map_err(|e| format!("{n}: {e}"))?;
    if &sha256_hex(&bytes) != want {
        return Err(Refused::bad(format!("{n} does not match SHA256SUMS")));
    }
    let pinned = sha256_hex(
        &gh.file_at_tag(commit, MAC_INSTALL_SH_PATH)
            .map_err(|e| format!("cannot read the Mac install.sh at {tag}: {e}"))?,
    );
    let member = format!("tentacle-{v}-{MAC_TARGET}/dist/macos/install.sh");
    let inside = gh
        .tar_member(&file, &member)
        .map_err(|e| format!("the Mac install.sh is not in {n}: {e}"))?;
    if sha256_hex(&inside) != pinned {
        return Err(Refused::bad(format!(
            "the Mac install.sh in {n} differs from the one at {tag}"
        )));
    }
    Ok(MacPin {
        sha: want.clone(),
        install_sh: pinned,
    })
}

/// Where the Home Assistant app's config is in the repository.
pub const APP_CONFIG_PATH: &str = "addons/tentacle/config.yaml";

/// The app version a config file says (`version: "0.1.18"`, quoted or not).
pub fn app_version(config: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(config).map_err(|_| "the app config is not text")?;
    let v = text
        .lines()
        .find_map(|l| l.strip_prefix("version:"))
        .map(|r| r.trim().trim_matches('"').to_owned())
        .ok_or("the app config has no version line")?;
    if super::script::valid_version(&v) {
        Ok(v)
    } else {
        Err("the app config's version is not readable".into())
    }
}

/// Where `install.sh` is in the repository.
pub const INSTALL_SH_PATH: &str = "crates/tentacle/dist/install.sh";

/// Why a release was refused.
#[derive(Debug, Clone)]
pub struct Refused {
    pub why: String,
    /// The files were read and do not check out: a wrong checksum, a script
    /// that is not the one at the tag, a tag that moved or is not on main.
    /// Anything that could be GitHub not answering is not this. A refused
    /// attestation is not either: `gh` exits the same way for "not signed"
    /// and "could not ask".
    pub bad_files: bool,
}

impl Refused {
    fn bad(why: String) -> Refused {
        Refused {
            why,
            bad_files: true,
        }
    }
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused {
            why,
            bad_files: false,
        }
    }
}

impl From<&str> for Refused {
    fn from(why: &str) -> Refused {
        why.to_owned().into()
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// Run every trust check. The error is the plain reason for refusing.
pub fn verify(gh: &dyn Github, v: Version, work: &Path) -> Result<Verified, Refused> {
    let tag = v.tag();
    // the tag is resolved to a commit once; every later check uses that commit
    let commit = gh
        .resolve_tag(&tag)
        .map_err(|e| format!("cannot resolve {tag}: {e}"))?;
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!("{tag} did not resolve to a commit sha").into());
    }
    if !gh
        .tag_on_main(&commit)
        .map_err(|e| format!("cannot tell whether {tag} is on main: {e}"))?
    {
        return Err(Refused::bad(format!(
            "{tag} does not point at a commit on main"
        )));
    }
    std::fs::create_dir_all(work).map_err(|e| format!("work dir: {e}"))?;
    let mut names: Vec<String> = TARGETS.iter().map(|t| v.tarball(t)).collect();
    names.push("SHA256SUMS".into());
    gh.download(&tag, &names, work)
        .map_err(|e| format!("download of {tag} failed: {e}"))?;
    // the attestation of every file, before anything is read from it
    for n in &names {
        gh.attest(&work.join(n), &tag, &commit)
            .map_err(|e| format!("attestation of {n} refused: {e}"))?;
    }
    let sums =
        std::fs::read_to_string(work.join("SHA256SUMS")).map_err(|e| format!("SHA256SUMS: {e}"))?;
    let sums = parse_sums(&sums)?;
    let mut sha = BTreeMap::new();
    for t in TARGETS {
        let n = v.tarball(t);
        let want = sums
            .get(&n)
            .ok_or_else(|| format!("SHA256SUMS has no line for {n}"))?;
        let bytes = std::fs::read(work.join(&n)).map_err(|e| format!("{n}: {e}"))?;
        if &sha256_hex(&bytes) != want {
            return Err(Refused::bad(format!("{n} does not match SHA256SUMS")));
        }
        sha.insert(t.to_owned(), want.clone());
    }
    // install.sh: the copy inside the tarball must equal the file at the tag
    let pinned = sha256_hex(
        &gh.file_at_tag(&commit, INSTALL_SH_PATH)
            .map_err(|e| format!("cannot read install.sh at {tag}: {e}"))?,
    );
    for t in TARGETS {
        let member = format!("tentacle-{v}-{t}/dist/install.sh");
        let inside = gh
            .tar_member(&work.join(v.tarball(t)), &member)
            .map_err(|e| format!("install.sh is not in the {t} tarball: {e}"))?;
        if sha256_hex(&inside) != pinned {
            return Err(Refused::bad(format!(
                "install.sh in the {t} tarball differs from install.sh at {tag}"
            )));
        }
    }
    let mac = verify_mac(gh, v, &commit, &sums, work);
    let mac_bad_files = mac.as_ref().is_err_and(|e| e.bad_files);
    let mac = mac.map_err(|e| e.why);
    let app = gh
        .file_at_tag(&commit, APP_CONFIG_PATH)
        .map_err(|e| format!("cannot read the app config at {tag}: {e}"))
        .and_then(|b| app_version(&b));
    // a tag that moved while this ran is not trusted
    let again = gh
        .resolve_tag(&tag)
        .map_err(|e| format!("cannot resolve {tag} again: {e}"))?;
    if again != commit {
        return Err(Refused::bad(format!(
            "{tag} moved from {commit} to {again} during the checks"
        )));
    }
    Ok(Verified {
        version: v,
        sha,
        install_sh: pinned,
        dir: work.to_owned(),
        mac,
        mac_bad_files,
        app,
    })
}

/// `FT-123` ticket ids in commit subjects, in order, once each.
pub fn tickets_in(subjects: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in subjects {
        let b = s.as_bytes();
        let mut i = 0;
        while i + 3 < b.len() {
            if &b[i..i + 3] == b"FT-" && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
                let d: String = s[i + 3..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .take(6)
                    .collect();
                if !d.is_empty() {
                    let id = format!("FT-{d}");
                    if !out.contains(&id) {
                        out.push(id);
                    }
                    i += 3 + d.len();
                    continue;
                }
            }
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_sort_as_numbers() {
        assert!(Version::parse("0.3.9").unwrap() < Version::parse("0.3.10").unwrap());
        assert_eq!(Version::parse("0.3"), None);
        assert_eq!(Version::parse("0.3.1.2"), None);
        assert_eq!(Version::parse("0.3.x"), None);
        assert_eq!(Version::parse("0.3.-1"), None);
        assert_eq!(
            Version::from_tag("tentacle-v0.3.21"),
            Some(Version(0, 3, 21))
        );
        assert_eq!(Version::from_tag("v0.3.21"), None);
    }

    #[test]
    fn newest_ignores_other_tags() {
        let tags: Vec<String> = [
            "v1.0.0",
            "tentacle-v0.3.9",
            "tentacle-v0.3.21",
            "tentacle-v0.3.10",
            "tentacle-v0.3.21-rc1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            newest_two(&tags),
            (Some(Version(0, 3, 21)), Some(Version(0, 3, 10)))
        );
        assert_eq!(newest_two(&[]), (None, None));
    }

    #[test]
    fn sums_are_strict() {
        let h = "a".repeat(64);
        let ok = parse_sums(&format!("{h}  tentacle-0.3.21-x.tar.gz\n")).unwrap();
        assert_eq!(ok["tentacle-0.3.21-x.tar.gz"], h);
        assert!(parse_sums(&format!("{h} tentacle.tar.gz")).is_err());
        assert!(parse_sums(&format!("{}  f", "A".repeat(64))).is_err());
        assert!(parse_sums(&format!("{h}  ../f")).is_err());
        assert!(parse_sums(&format!("{h}  f\n{h}  f\n")).is_err());
    }

    #[test]
    fn ticket_ids_come_out_once_in_order() {
        let s = vec![
            "kora-core scrubber: x (FT-1236) (#837)".to_string(),
            "fix (FT-1235 part 1, FT-1234) and FT-1236 again".to_string(),
            "NOFT-9 is not one; FT-x neither".to_string(),
        ];
        assert_eq!(tickets_in(&s), ["FT-1236", "FT-1235", "FT-1234"]);
    }
}
