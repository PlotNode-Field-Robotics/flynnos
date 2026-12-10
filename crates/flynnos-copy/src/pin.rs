//! The workers' pinned procedures (FT-174): `claude -p`, the Agent SDK and
//! CI get no skills from an MCP server, so a worker clone carries a copy of
//! the current procedures on disk, pinned by digest and checked before use.
//!
//! `flynnos-copy pin <dir> [--name N]... -- <door>` reads the current (listed
//! procedures, unless names are given)
//! version of each procedure through the normal door (`get @skill` and
//! `get @skill/<name>`, every file by `resources/read`, its bytes checked
//! against their hash), checks every file the way the server does, works
//! the manifest digest out again, and only then writes:
//!
//! - `<dir>/.claude/skills/<name>/<path>` for every file (where Claude Code
//!   finds project skills);
//! - `<dir>/.claude/skills/flynnos-pin.json` (format [`FORMAT`]): each
//!   procedure's name, version, record, digest, focus and manifest.
//!
//! `flynnos-copy pin-verify <dir>` checks a pinned copy before a worker
//! starts: every file is there with its hash and size and passes the file
//! checks, no file or skill folder is there that the pin did not write, each
//! digest is what its manifest gives, and (since a clone agreeing with
//! itself proves nothing) the digests match what the launcher expects
//! (`--expect name=digest`, or `FLYNNOS_PIN_EXPECT`) and/or what the server
//! confirmed (through a door). Exit 0 only when every check passes.
//!
//! A pin replaces only folders the last pin wrote and that still hold
//! exactly what it wrote; anything else of the same name is refused.

use crate::door::Door;
use flynnos_records::procedure::{self, Manifest, ManifestFile, SKILL_FILE};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The pin file's format.
pub const FORMAT: &str = "procedure-pin/1";
/// The pin file, in the skills folder.
pub const PIN_FILE: &str = "flynnos-pin.json";
/// Where Claude Code finds a project's skills.
pub const SKILLS_DIR: &str = ".claude/skills";
/// The most bytes asked for in one `get`.
pub(crate) const MAX_BYTES: u64 = 200_000;

/// The command's GEM entries: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "flynnos-copy pin",
        "flynnos-copy pin DIR [--name NAME]... -- DOOR...",
        "write the current listed procedures (or the ones named) into a worker clone's .claude/skills, pinned by digest and checked (claude -p gets no server skills)",
    ),
    (
        "flynnos-copy pin-verify",
        "flynnos-copy pin-verify DIR [--expect NAME=DIGEST]... [-- DOOR...]",
        "check a worker clone's pinned procedures against the launcher's expected digests and/or the server: hashes, sizes, file checks, digests, no extra files or skills",
    ),
];

/// One pinned procedure version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    pub name: String,
    pub version: i64,
    /// The `PRC-n` that holds it.
    pub id: String,
    pub digest: String,
    pub focus_on: Vec<String>,
    pub files: Vec<ManifestFile>,
}

impl Pinned {
    pub(crate) fn manifest(&self) -> Manifest {
        Manifest::new(&self.name, self.version, &self.focus_on, &self.files)
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({"name": self.name, "version": self.version, "id": self.id,
            "digest": self.digest, "focus_on": self.focus_on,
            "files": self.files.iter().map(ManifestFile::to_json).collect::<Vec<_>>()})
    }

    pub(crate) fn from_json(v: &Value) -> Result<Pinned, String> {
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("the pin has no {k}"))
        };
        let name = s("name")?;
        procedure::name_ok(&name)?;
        Ok(Pinned {
            version: v
                .get("version")
                .and_then(Value::as_i64)
                .ok_or("the pin has no version")?,
            id: s("id")?,
            digest: s("digest")?,
            focus_on: v
                .get("focus_on")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            files: procedure::files_of(v.get("files").unwrap_or(&Value::Null))
                .map_err(|e| format!("{name}: {e}"))?,
            name,
        })
    }
}

/// One file's bytes against its manifest entry and the server's checks.
pub(crate) fn check_bytes(p: &Pinned, f: &ManifestFile, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() as u64 != f.size {
        return Err(format!(
            "{}/{}: {} bytes, the manifest says {}",
            p.name,
            f.path,
            bytes.len(),
            f.size
        ));
    }
    let hex = hex(&disc_sha256::sha256(bytes));
    if hex != f.sha256 {
        return Err(format!(
            "{}/{}: the sha256 is not the manifest's",
            p.name, f.path
        ));
    }
    let text = procedure::check_file(&f.path, bytes).map_err(|e| format!("{}: {e}", p.name))?;
    if f.path == SKILL_FILE {
        procedure::check_skill_md(&text, &p.name)
            .map_err(|e| format!("{}/{SKILL_FILE}: {e}", p.name))?;
    }
    Ok(text)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The digest of `p`'s manifest is the digest it names.
pub(crate) fn digest_ok(p: &Pinned) -> Result<(), String> {
    let d = p.manifest().digest();
    if d == p.digest {
        Ok(())
    } else {
        Err(format!(
            "{}: the manifest gives {d}, not {}",
            p.name, p.digest
        ))
    }
}

/// Read the current version of each procedure through `door`, every file
/// checked: with no `names`, every listed procedure (one whose
/// `metadata:` has a `flynnos-catalogue` line, F-074); with names, exactly those.
/// Returns each version with its files' text.
pub fn fetch(door: &mut dyn Door, names: &[String]) -> Result<Vec<(Pinned, Vec<String>)>, String> {
    // without names, only listed procedures are pinned
    let worker_only = names.is_empty();
    let names: Vec<String> = if names.is_empty() {
        let r = door
            .call("get", json!({"ids": ["@skill"], "max_bytes": MAX_BYTES}))
            .map_err(|e| format!("get @skill: {e}"))?;
        if r.is_error {
            return Err(format!("get @skill refused: {}", r.body));
        }
        r.body["items"][0]["fields"]["procedures"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p["name"].as_str().map(str::to_owned))
            .collect()
    } else {
        names.to_vec()
    };
    let mut out = Vec::new();
    for n in names {
        procedure::name_ok(&n)?;
        let id = format!("@skill/{n}");
        let r = door
            .call("get", json!({"ids": [id], "max_bytes": MAX_BYTES}))
            .map_err(|e| format!("get {id}: {e}"))?;
        let f = &r.body["items"][0]["fields"];
        if r.is_error || f["served"] != json!(true) || f["current"] != json!(true) {
            return Err(format!(
                "{id} is not served: {}",
                f["reason"].as_str().unwrap_or("no current version")
            ));
        }
        let p = Pinned::from_json(&json!({"name": f["name"], "version": f["version"],
            "id": f["record"]["id"], "digest": f["digest"], "focus_on": f["focus_on"],
            "files": f["files"]}))?;
        if p.name != n {
            return Err(format!("{id} answered with {}", p.name));
        }
        if worker_only && !f["catalogues"].as_array().is_some_and(|c| !c.is_empty()) {
            continue; // a runbook (not listed): pinned only by --name
        }
        digest_ok(&p)?;
        let mut texts = Vec::new();
        for file in &p.files {
            let bytes = door
                .read_blob(&file.sha256)
                .map_err(|e| format!("{n}/{}: {e}", file.path))?;
            texts.push(check_bytes(&p, file, &bytes)?);
        }
        out.push((p, texts));
    }
    if out.is_empty() {
        return Err("no procedure to pin (none is listed; name one with --name)".into());
    }
    Ok(out)
}

fn skills_dir(dir: &Path) -> PathBuf {
    dir.join(SKILLS_DIR)
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// `.claude`, the skills folder and the pin file are real files and folders,
/// never links (a link would send the write, or the check, somewhere else).
fn no_links(dir: &Path) -> Result<(), String> {
    let root = skills_dir(dir);
    for p in [dir.join(".claude"), root.clone(), root.join(PIN_FILE)] {
        if is_link(&p) {
            return Err(format!(
                "{} is a link; a pinned copy never goes through one",
                p.display()
            ));
        }
    }
    Ok(())
}

/// The procedures of the pin file at `dir`: `Ok(None)` when there is none.
fn read_pin(dir: &Path) -> Result<Option<Vec<Pinned>>, String> {
    let pin_path = skills_dir(dir).join(PIN_FILE);
    let text = match std::fs::read_to_string(&pin_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", pin_path.display())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("{PIN_FILE} is not JSON"))?;
    if v["format"] != json!(FORMAT) {
        return Err(format!("{PIN_FILE} is not {FORMAT}"));
    }
    let mut out = Vec::new();
    for p in v["procedures"].as_array().into_iter().flatten() {
        out.push(Pinned::from_json(p)?);
    }
    Ok(Some(out))
}

/// Write `pins` into the clone at `dir`, the pin file last (it is removed
/// first, so a half-written copy never verifies). `now` is recorded in it.
///
/// With `all`, the pin is the whole set: a folder the last pin wrote that is
/// not pinned now is removed. Without it (`--name`), the other pinned
/// procedures are kept as they were. A folder is replaced or removed only
/// when the last pin wrote it and it still holds exactly what that pin
/// wrote; any other folder of the same name is refused, never overwritten.
pub fn write(
    dir: &Path,
    pins: &[(Pinned, Vec<String>)],
    now: &str,
    all: bool,
) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    no_links(dir)?;
    let root = skills_dir(dir);
    std::fs::create_dir_all(&root).map_err(|e| io(&root, e))?;
    no_links(dir)?;
    let old = read_pin(dir)?.unwrap_or_default();
    let new_names: Vec<&str> = pins.iter().map(|(p, _)| p.name.as_str()).collect();
    // every folder touched is checked before anything changes
    let mut remove = Vec::new();
    for (p, _) in pins {
        let d = root.join(&p.name);
        if std::fs::symlink_metadata(&d).is_err() {
            continue;
        }
        let Some(o) = old.iter().find(|o| o.name == p.name) else {
            return Err(format!(
                "{} is there and the last pin did not write it; move it away first",
                d.display()
            ));
        };
        let mut errs = Vec::new();
        check_folder(&root, o, &mut errs);
        if !errs.is_empty() {
            return Err(format!(
                "{} changed since it was pinned ({}); move it away first",
                d.display(),
                errs.join("; ")
            ));
        }
        remove.push(d);
    }
    let mut keep: Vec<Pinned> = Vec::new();
    for o in &old {
        if new_names.contains(&o.name.as_str()) {
            continue;
        }
        if !all {
            keep.push(o.clone());
            continue;
        }
        let d = root.join(&o.name);
        if std::fs::symlink_metadata(&d).is_err() {
            continue;
        }
        let mut errs = Vec::new();
        check_folder(&root, o, &mut errs);
        if !errs.is_empty() {
            return Err(format!(
                "{} is no longer pinned but changed since it was ({}); move it away first",
                d.display(),
                errs.join("; ")
            ));
        }
        remove.push(d);
    }
    let pin_path = root.join(PIN_FILE);
    match std::fs::remove_file(&pin_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(&pin_path, e)),
    }
    for d in remove {
        std::fs::remove_dir_all(&d).map_err(|e| io(&d, e))?;
    }
    for (p, texts) in pins {
        let d = root.join(&p.name);
        std::fs::create_dir(&d).map_err(|e| io(&d, e))?;
        for (f, t) in p.files.iter().zip(texts) {
            let path = d.join(&f.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
            }
            create_new(&path, t.as_bytes())?;
        }
    }
    let mut all_pins = keep;
    all_pins.extend(pins.iter().map(|(p, _)| p.clone()));
    all_pins.sort_by(|a, b| a.name.cmp(&b.name));
    let file = json!({"format": FORMAT, "written": now,
        "procedures": all_pins.iter().map(Pinned::to_json).collect::<Vec<_>>()});
    let tmp = root.join(format!("{PIN_FILE}.tmp"));
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(&tmp, e)),
    }
    create_new(&tmp, format!("{file:#}\n").as_bytes())?;
    std::fs::rename(&tmp, &pin_path).map_err(|e| io(&pin_path, e))
}

/// Write a file that must not exist yet (never through a link).
fn create_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Every file under `d`, as paths relative to it with `/`.
fn walk(d: &Path, base: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for e in std::fs::read_dir(d)? {
        let e = e?;
        let t = e.file_type()?;
        let p = e.path();
        if t.is_dir() {
            walk(&p, base, out)?;
        } else {
            let rel = p.strip_prefix(base).unwrap_or(&p);
            out.push(
                rel.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
    }
    Ok(())
}

/// One pinned procedure's folder against its manifest: every file there,
/// not a link, at its hash and size, passing the file checks, and nothing
/// else; and the manifest gives the digest.
fn check_folder(root: &Path, p: &Pinned, errs: &mut Vec<String>) {
    if let Err(e) = digest_ok(p) {
        errs.push(e);
    }
    let d = root.join(&p.name);
    if is_link(&d) {
        errs.push(format!("{} is a link", p.name));
        return;
    }
    for f in &p.files {
        let path = d.join(&f.path);
        if is_link(&path) {
            errs.push(format!("{}/{} is a link", p.name, f.path));
            continue;
        }
        match std::fs::read(&path) {
            Ok(b) => {
                if let Err(e) = check_bytes(p, f, &b) {
                    errs.push(e);
                }
            }
            Err(e) => errs.push(format!("{}/{}: {e}", p.name, f.path)),
        }
    }
    let mut found = Vec::new();
    if let Err(e) = walk(&d, &d, &mut found) {
        errs.push(format!("{}: {e}", p.name));
    }
    for extra in found
        .iter()
        .filter(|x| !p.files.iter().any(|f| &&f.path == x))
    {
        errs.push(format!("{}/{extra} is not in the manifest", p.name));
    }
}

/// What the launcher says must be pinned: `name=sha256:<hex>` pairs, from
/// `--expect` or [`EXPECT_ENV`] (comma or space separated).
pub fn parse_expect(items: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for it in items
        .iter()
        .flat_map(|s| s.split([',', ' ']))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (n, d) = it
            .split_once('=')
            .ok_or_else(|| format!("{it:?} is not name=sha256:<hex>"))?;
        procedure::name_ok(n)?;
        if !procedure::digest_ok(d) {
            return Err(format!(
                "{it:?}: the digest is sha256: and 64 lowercase hex digits"
            ));
        }
        if out.iter().any(|(x, _): &(String, String)| x == n) {
            return Err(format!("{n} is expected twice"));
        }
        out.push((n.to_owned(), d.to_owned()));
    }
    Ok(out)
}

/// The environment variable a launcher sets with the expected pins.
pub const EXPECT_ENV: &str = "FLYNNOS_PIN_EXPECT";

/// Check the pinned copy at `dir`. The copy agreeing with itself is not
/// enough, so the digests are also checked against something outside the
/// clone: `expect` (exactly these names at these digests) and/or `door`
/// (each pinned digest is one the owner confirmed: `get @skill/<n>@<d>`).
/// At least one must be given. Also refused: an empty pin, and a skill
/// folder the pin did not write (a worker loads every skill there). `Ok`
/// lists what is pinned; `Err` lists every problem found.
pub fn verify(
    dir: &Path,
    expect: Option<&[(String, String)]>,
    door: Option<&mut dyn Door>,
) -> Result<Vec<Pinned>, Vec<String>> {
    if expect.is_none() && door.is_none() {
        return Err(vec![format!(
            "nothing outside the clone to check against: give --expect (or {EXPECT_ENV}) or a door"
        )]);
    }
    no_links(dir).map_err(|e| vec![e])?;
    let root = skills_dir(dir);
    let pins = match read_pin(dir) {
        Ok(Some(p)) => p,
        Ok(None) => return Err(vec![format!("{} has no {PIN_FILE}", root.display())]),
        Err(e) => return Err(vec![e]),
    };
    let mut errs = Vec::new();
    if pins.is_empty() {
        errs.push(format!("{PIN_FILE} pins no procedure"));
    }
    for p in &pins {
        check_folder(&root, p, &mut errs);
    }
    // a skill the pin did not write
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == PIN_FILE {
                continue;
            }
            if !pins.iter().any(|p| p.name == n) {
                errs.push(format!("{n} is in {SKILLS_DIR} but not in the pin"));
            }
        }
    }
    if let Some(want) = expect {
        for (n, d) in want {
            match pins.iter().find(|p| &p.name == n) {
                None => errs.push(format!("{n} is expected and not pinned")),
                Some(p) if &p.digest != d => {
                    errs.push(format!("{n} is pinned at {}, expected {d}", p.digest))
                }
                Some(_) => {}
            }
        }
        for p in &pins {
            if !want.iter().any(|(n, _)| n == &p.name) {
                errs.push(format!("{} is pinned and not expected", p.name));
            }
        }
    }
    if let Some(door) = door {
        for p in &pins {
            let id = format!("@skill/{}@{}", p.name, p.digest);
            match door.call("get", json!({"ids": [id], "max_bytes": MAX_BYTES})) {
                Err(e) => errs.push(format!("get {id}: {e}")),
                Ok(r) => {
                    let f = &r.body["items"][0]["fields"];
                    if r.is_error || f["served"] != json!(true) || f["digest"] != json!(p.digest) {
                        errs.push(format!(
                            "{}: the server does not serve {} ({})",
                            p.name,
                            p.digest,
                            f["reason"].as_str().unwrap_or("not confirmed")
                        ));
                    }
                }
            }
        }
    }
    if errs.is_empty() { Ok(pins) } else { Err(errs) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door::{DoorError, Reply};
    use std::collections::HashMap;

    const SKILL: &str = "---\nname: work-ticket\ndescription: Work one ticket.\n---\n# Work\n";

    fn file(path: &str, text: &str) -> ManifestFile {
        ManifestFile {
            path: path.into(),
            sha256: hex(&disc_sha256::sha256(text.as_bytes())),
            size: text.len() as u64,
        }
    }

    /// A door that serves one procedure the way the server does.
    struct Fake {
        fields: Value,
        blobs: HashMap<String, Vec<u8>>,
    }

    impl Fake {
        fn new(files: &[(&str, &str)]) -> Fake {
            let mf: Vec<ManifestFile> = files.iter().map(|(p, t)| file(p, t)).collect();
            let digest = Manifest::new("work-ticket", 2, &["task".to_owned()], &mf).digest();
            Fake {
                fields: json!({"served": true, "current": true, "name": "work-ticket",
                    "version": 2, "digest": digest, "focus_on": ["task"],
                    "record": {"id": "PRC-7"}, "catalogues": ["worker"],
                    "files": mf.iter().map(ManifestFile::to_json).collect::<Vec<_>>()}),
                blobs: files
                    .iter()
                    .map(|(p, t)| (file(p, t).sha256, t.as_bytes().to_vec()))
                    .collect(),
            }
        }
    }

    impl Door for Fake {
        fn call(&mut self, tool: &str, args: Value) -> Result<Reply, DoorError> {
            assert_eq!(tool, "get");
            let id = args["ids"][0].as_str().unwrap_or("").to_owned();
            let body = if id == "@skill" {
                json!({"items": [{"fields": {"procedures": [{"name": "work-ticket"}]}}]})
            } else if let Some((_, d)) = id.rsplit_once('@').filter(|_| id.contains("@sha256:"))
                && d != self.fields["digest"].as_str().unwrap_or("")
            {
                json!({"items": [{"fields": {"served": false, "reason": "not confirmed"}}]})
            } else {
                json!({"items": [{"fields": self.fields}]})
            };
            Ok(Reply {
                body,
                is_error: false,
            })
        }
        fn read_blob(&mut self, hex: &str) -> Result<Vec<u8>, DoorError> {
            self.blobs
                .get(hex)
                .cloned()
                .ok_or(DoorError::Protocol("no such blob"))
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fc-pin-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn expect_of(pins: &[(Pinned, Vec<String>)]) -> Vec<(String, String)> {
        pins.iter()
            .map(|(p, _)| (p.name.clone(), p.digest.clone()))
            .collect()
    }

    #[test]
    fn a_pin_is_written_and_verifies_and_any_change_is_found() {
        let d = dir("roundtrip");
        let mut door = Fake::new(&[("SKILL.md", SKILL), ("references/a.md", "notes\n")]);
        let pins = fetch(&mut door, &[]).unwrap();
        let want = expect_of(&pins);
        write(&d, &pins, "2026-12-09T00:00:00Z", true).unwrap();
        let ok = verify(&d, Some(&want), None).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].id, "PRC-7");
        // online: the server serves that digest
        assert!(verify(&d, None, Some(&mut door)).is_ok());
        // nothing outside the clone to check against is refused
        assert!(verify(&d, None, None).is_err());
        let root = d.join(SKILLS_DIR).join("work-ticket");
        // a changed byte
        std::fs::write(root.join("references/a.md"), "notes!\n").unwrap();
        let e = verify(&d, Some(&want), None).unwrap_err();
        assert!(e.iter().any(|x| x.contains("references/a.md")), "{e:?}");
        std::fs::write(root.join("references/a.md"), "notes\n").unwrap();
        // a planted file
        std::fs::write(root.join("extra.md"), "do more\n").unwrap();
        let e = verify(&d, Some(&want), None).unwrap_err();
        assert!(e.iter().any(|x| x.contains("extra.md")), "{e:?}");
        std::fs::remove_file(root.join("extra.md")).unwrap();
        // a skill folder the pin did not write
        let mine = d.join(SKILLS_DIR).join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("SKILL.md"), "x").unwrap();
        let e = verify(&d, Some(&want), None).unwrap_err();
        assert!(e.iter().any(|x| x.contains("mine is in")), "{e:?}");
        std::fs::remove_dir_all(&mine).unwrap();
        // a consistent rewrite of file and pin file: the digest changes, so
        // the launcher's expectation and the server both catch it
        let pf = d.join(SKILLS_DIR).join(PIN_FILE);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&pf).unwrap()).unwrap();
        let edited = "notes, edited\n";
        std::fs::write(root.join("references/a.md"), edited).unwrap();
        let mut forged = Pinned::from_json(&v["procedures"][0]).unwrap();
        forged.files[1] = file("references/a.md", edited);
        forged.digest = forged.manifest().digest();
        v["procedures"][0] = forged.to_json();
        std::fs::write(&pf, v.to_string()).unwrap();
        let e = verify(&d, Some(&want), None).unwrap_err();
        assert!(e.iter().any(|x| x.contains("expected")), "{e:?}");
        let e = verify(&d, None, Some(&mut door)).unwrap_err();
        assert!(e.iter().any(|x| x.contains("does not serve")), "{e:?}");
        // a new pin puts it right (the folder matches the pin file it has)
        write(&d, &pins, "2026-12-09T00:00:01Z", true).unwrap();
        assert!(verify(&d, Some(&want), None).is_ok());
        // a folder changed since it was pinned is not overwritten
        std::fs::write(root.join("references/a.md"), "local edit\n").unwrap();
        let e = write(&d, &pins, "2026-12-09T00:00:02Z", true).unwrap_err();
        assert!(e.contains("changed since"), "{e}");
        assert_eq!(
            std::fs::read_to_string(root.join("references/a.md")).unwrap(),
            "local edit\n"
        );
        std::fs::write(root.join("references/a.md"), "notes\n").unwrap();
        // an empty pin is refused
        std::fs::write(&pf, json!({"format": FORMAT, "procedures": []}).to_string()).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(verify(&d, Some(&[]), None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pin_never_replaces_what_it_did_not_write_or_goes_through_a_link() {
        let d = dir("foreign");
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        let pins = fetch(&mut door, &[]).unwrap();
        // a folder of the same name the pin did not write
        let theirs = d.join(SKILLS_DIR).join("work-ticket");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("SKILL.md"), "mine").unwrap();
        let e = write(&d, &pins, "t", true).unwrap_err();
        assert!(e.contains("did not write"), "{e}");
        assert_eq!(
            std::fs::read_to_string(theirs.join("SKILL.md")).unwrap(),
            "mine"
        );
        std::fs::remove_dir_all(d.join(".claude")).unwrap();
        // links on the way are refused
        #[cfg(unix)]
        {
            let elsewhere = dir("foreign-target");
            std::os::unix::fs::symlink(&elsewhere, d.join(".claude")).unwrap();
            assert!(
                write(&d, &pins, "t", true)
                    .unwrap_err()
                    .contains("is a link")
            );
            assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());
            std::fs::remove_file(d.join(".claude")).unwrap();
            let root = d.join(SKILLS_DIR);
            std::fs::create_dir_all(&root).unwrap();
            std::os::unix::fs::symlink(elsewhere.join("x.json"), root.join(PIN_FILE)).unwrap();
            assert!(
                write(&d, &pins, "t", true)
                    .unwrap_err()
                    .contains("is a link")
            );
            std::fs::remove_file(root.join(PIN_FILE)).unwrap();
            let _ = std::fs::remove_dir_all(&elsewhere);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pinning_one_name_keeps_the_other_pins() {
        let d = dir("partial");
        let mut a = Fake::new(&[("SKILL.md", SKILL)]);
        let pa = fetch(&mut a, &[]).unwrap();
        write(&d, &pa, "t", true).unwrap();
        // a second procedure, pinned by --name
        let other = "---\nname: fix-ci\ndescription: Fix CI.\n---\n# Fix\n";
        let mf = vec![file("SKILL.md", other)];
        let pb = vec![(
            Pinned {
                name: "fix-ci".into(),
                version: 1,
                id: "PRC-9".into(),
                digest: Manifest::new("fix-ci", 1, &[], &mf).digest(),
                focus_on: Vec::new(),
                files: mf,
            },
            vec![other.to_owned()],
        )];
        write(&d, &pb, "t", false).unwrap();
        let mut want = expect_of(&pa);
        want.extend(expect_of(&pb));
        let ok = verify(&d, Some(&want), None).unwrap();
        assert_eq!(ok.len(), 2);
        // a full pin of only the first removes the second (it is unchanged)
        write(&d, &pa, "t", true).unwrap();
        assert!(!d.join(SKILLS_DIR).join("fix-ci").exists());
        assert!(verify(&d, Some(&expect_of(&pa)), None).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn nothing_is_written_when_a_file_fails_its_checks() {
        let d = dir("refuse");
        for files in [
            vec![
                ("SKILL.md", SKILL),
                ("references/a.md", "zero\u{200B}width\n"),
            ],
            vec![("SKILL.md", "---\nname: other\ndescription: d\n---\n")],
        ] {
            let mut door = Fake::new(&files);
            assert!(fetch(&mut door, &[]).is_err());
        }
        // a blob whose bytes are not the manifest's
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        let h = file("SKILL.md", SKILL).sha256;
        door.blobs.insert(h, b"something else".to_vec());
        assert!(fetch(&mut door, &[]).is_err());
        // a digest that is not the manifest's
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        door.fields["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        assert!(
            fetch(&mut door, &[])
                .unwrap_err()
                .contains("manifest gives")
        );
        // any listed word (desk too) is pinned without a name (F-074)
        let mut desk = Fake::new(&[("SKILL.md", SKILL)]);
        desk.fields["catalogues"] = json!(["desk"]);
        assert_eq!(fetch(&mut desk, &[]).unwrap().len(), 1);
        // a runbook (not listed): only by name
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        door.fields["catalogues"] = json!([]);
        assert!(
            fetch(&mut door, &[])
                .unwrap_err()
                .contains("none is listed")
        );
        assert_eq!(
            fetch(&mut door, &["work-ticket".to_owned()]).unwrap().len(),
            1
        );
        // not served
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        door.fields["served"] = json!(false);
        assert!(fetch(&mut door, &[]).is_err());
        assert!(!d.join(SKILLS_DIR).join(PIN_FILE).exists());
        assert!(verify(&d, Some(&[]), None).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
