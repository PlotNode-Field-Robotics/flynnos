//! The workers' pinned procedures (FT-174): `claude -p`, the Agent SDK and
//! CI get no skills from an MCP server, so a worker clone carries a copy of
//! the current procedures on disk, pinned by digest and checked before use.
//!
//! `flynnos-copy pin <dir> [--name N]... -- <door>` reads the current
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
//! `flynnos-copy pin-verify <dir>` checks a pinned copy offline: every file
//! is there with its hash and size and passes the file checks, no file is
//! there that the manifest does not name, and each digest is what its
//! manifest gives. A worker runs it before it starts (exit 0 only when every
//! check passes).
//!
//! Only folders this pin wrote are replaced: other skills in the clone are
//! left alone.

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
const MAX_BYTES: u64 = 200_000;

/// The command's GEM entries: name, synopsis, help.
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "flynnos-copy pin",
        "flynnos-copy pin DIR [--name NAME]... -- DOOR...",
        "write the current procedures into a worker clone's .claude/skills, pinned by digest and checked (claude -p gets no server skills)",
    ),
    (
        "flynnos-copy pin-verify",
        "flynnos-copy pin-verify DIR",
        "check a worker clone's pinned procedures offline: hashes, sizes, file checks, digests, no extra files",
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
    fn manifest(&self) -> Manifest {
        Manifest::new(&self.name, self.version, &self.focus_on, &self.files)
    }

    fn to_json(&self) -> Value {
        json!({"name": self.name, "version": self.version, "id": self.id,
            "digest": self.digest, "focus_on": self.focus_on,
            "files": self.files.iter().map(ManifestFile::to_json).collect::<Vec<_>>()})
    }

    fn from_json(v: &Value) -> Result<Pinned, String> {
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
fn check_bytes(p: &Pinned, f: &ManifestFile, bytes: &[u8]) -> Result<String, String> {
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

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The digest of `p`'s manifest is the digest it names.
fn digest_ok(p: &Pinned) -> Result<(), String> {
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

/// Read the current version of each procedure (all, or `names`) through
/// `door`, every file checked. Returns each version with its files' text.
pub fn fetch(door: &mut dyn Door, names: &[String]) -> Result<Vec<(Pinned, Vec<String>)>, String> {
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
    Ok(out)
}

fn skills_dir(dir: &Path) -> PathBuf {
    dir.join(SKILLS_DIR)
}

/// The procedures named in the pin file at `dir`, if any.
fn pinned_names(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(skills_dir(dir).join(PIN_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .map(|v| {
            v["procedures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["name"].as_str().map(str::to_owned))
                .filter(|n| procedure::name_ok(n).is_ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Write `pins` into the clone at `dir`: each procedure's folder replaced
/// (and any folder the last pin wrote that is not pinned now removed), the
/// pin file last. `now` is the time recorded in the pin file.
pub fn write(dir: &Path, pins: &[(Pinned, Vec<String>)], now: &str) -> Result<(), String> {
    let root = skills_dir(dir);
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let old_names = pinned_names(dir);
    // the pin file goes first, so a half-written copy never verifies
    let pin_path = root.join(PIN_FILE);
    match std::fs::remove_file(&pin_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io(&pin_path, e)),
    }
    let now_names: Vec<&str> = pins.iter().map(|(p, _)| p.name.as_str()).collect();
    for old in old_names {
        if !now_names.contains(&old.as_str()) {
            let d = root.join(&old);
            if d.exists() {
                std::fs::remove_dir_all(&d).map_err(|e| io(&d, e))?;
            }
        }
    }
    for (p, texts) in pins {
        let d = root.join(&p.name);
        if d.exists() {
            std::fs::remove_dir_all(&d).map_err(|e| io(&d, e))?;
        }
        for (f, t) in p.files.iter().zip(texts) {
            let path = d.join(&f.path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| io(parent, e))?;
            }
            std::fs::write(&path, t).map_err(|e| io(&path, e))?;
        }
    }
    let file = json!({"format": FORMAT, "written": now,
        "procedures": pins.iter().map(|(p, _)| p.to_json()).collect::<Vec<_>>()});
    let tmp = root.join(format!("{PIN_FILE}.tmp"));
    std::fs::write(&tmp, format!("{file:#}\n")).map_err(|e| io(&tmp, e))?;
    std::fs::rename(&tmp, &pin_path).map_err(|e| io(&pin_path, e))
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

/// Check the pinned copy at `dir`: every procedure the pin file names, every
/// file. `Ok` lists what is pinned; `Err` lists every problem found.
pub fn verify(dir: &Path) -> Result<Vec<Pinned>, Vec<String>> {
    let root = skills_dir(dir);
    let pin_path = root.join(PIN_FILE);
    let text = std::fs::read_to_string(&pin_path)
        .map_err(|e| vec![format!("{}: {e}", pin_path.display())])?;
    let v: Value =
        serde_json::from_str(&text).map_err(|_| vec![format!("{PIN_FILE} is not JSON")])?;
    if v["format"] != json!(FORMAT) {
        return Err(vec![format!("{PIN_FILE} is not {FORMAT}")]);
    }
    let mut pins = Vec::new();
    let mut errs = Vec::new();
    for p in v["procedures"].as_array().into_iter().flatten() {
        match Pinned::from_json(p) {
            Ok(p) => pins.push(p),
            Err(e) => errs.push(e),
        }
    }
    for p in &pins {
        if let Err(e) = digest_ok(p) {
            errs.push(e);
        }
        let d = root.join(&p.name);
        if std::fs::symlink_metadata(&d).is_ok_and(|m| m.file_type().is_symlink()) {
            errs.push(format!("{} is a link", p.name));
            continue;
        }
        for f in &p.files {
            let path = d.join(&f.path);
            match std::fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => {
                    errs.push(format!("{}/{} is a link", p.name, f.path));
                    continue;
                }
                _ => {}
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
                    "record": {"id": "PRC-7"},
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
            let body = if args["ids"][0] == json!("@skill") {
                json!({"items": [{"fields": {"procedures": [{"name": "work-ticket"}]}}]})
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

    #[test]
    fn a_pin_is_written_and_verifies_and_any_change_is_found() {
        let d = dir("roundtrip");
        // another skill in the clone is left alone
        let mine = d.join(SKILLS_DIR).join("mine");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("SKILL.md"), "x").unwrap();
        let mut door = Fake::new(&[("SKILL.md", SKILL), ("references/a.md", "notes\n")]);
        let pins = fetch(&mut door, &[]).unwrap();
        write(&d, &pins, "2026-12-09T00:00:00Z").unwrap();
        let ok = verify(&d).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].id, "PRC-7");
        assert!(mine.join("SKILL.md").exists());
        let root = d.join(SKILLS_DIR).join("work-ticket");
        // a changed byte
        std::fs::write(root.join("references/a.md"), "notes!\n").unwrap();
        let e = verify(&d).unwrap_err();
        assert!(e.iter().any(|x| x.contains("references/a.md")), "{e:?}");
        std::fs::write(root.join("references/a.md"), "notes\n").unwrap();
        // a planted file
        std::fs::write(root.join("extra.md"), "do more\n").unwrap();
        let e = verify(&d).unwrap_err();
        assert!(e.iter().any(|x| x.contains("extra.md")), "{e:?}");
        std::fs::remove_file(root.join("extra.md")).unwrap();
        // a pin file edited to match an edited file still fails the digest
        let pf = d.join(SKILLS_DIR).join(PIN_FILE);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&pf).unwrap()).unwrap();
        let edited = "notes, edited\n";
        std::fs::write(root.join("references/a.md"), edited).unwrap();
        let ef = file("references/a.md", edited);
        v["procedures"][0]["files"][1] = ef.to_json();
        std::fs::write(&pf, v.to_string()).unwrap();
        let e = verify(&d).unwrap_err();
        assert!(e.iter().any(|x| x.contains("manifest gives")), "{e:?}");
        // a pin again puts it right
        write(&d, &pins, "2026-12-09T00:00:01Z").unwrap();
        assert!(verify(&d).is_ok());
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
        // not served
        let mut door = Fake::new(&[("SKILL.md", SKILL)]);
        door.fields["served"] = json!(false);
        assert!(fetch(&mut door, &[]).is_err());
        assert!(!d.join(SKILLS_DIR).join(PIN_FILE).exists());
        assert!(verify(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
