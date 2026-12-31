//! The `device_copy` tool (HydraP0id, FT-729): one file or folder from a
//! device to ARCADE, or one file from ARCADE to a device.
//!
//! A copy is an ordinary job on ARCADE, which is on the device list itself:
//! it pipes the bytes through `ssh` and compares both ends' SHA-256 after
//! they landed. So a copy can take as long as it needs, outlives a restart
//! of FlynnOS, and is checked and stopped like any other job.

use crate::core::{Core, Ident};
use crate::reach::{job_json, num};
use crate::result::{error, read_ok};
use flynnos_devices::files;
use flynnos_devices::plugin::Scope;
use flynnos_devices::reach::{JobReport, JobState, Machine, quoted};
use flynnos_tron::interim::reach::{Command, job_id};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// Reads `$1` on the device: the bytes go to stdout, and
/// `sha256 HASH STATUS file|folder` to stderr. A folder comes as a .tar.gz.
const READ: &str = r#"P=$1
[ -e "$P" ] || { echo "no such file or folder on the device: $P" >&2; exit 4; }
H() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c 1-64; }
T=$(mktemp -d) || exit 5
trap 'rm -rf "$T"' EXIT
mkfifo "$T/f" || exit 5
K=file
# a link to a folder means the folder
[ -d "$P" ] && { K=folder; P=$(cd "$P" && pwd -P) || exit 4; }
H < "$T/f" > "$T/h" &
{
  if [ "$K" = folder ]; then
    tar -czf - -C "$(dirname "$P")" "./$(basename "$P")"; R=$?
    # 1 is "a file changed while it was read" for GNU tar only; for any
    # other tar it can be a file that is missing from the copy
    [ "$R" = 1 ] && { tar --version 2>/dev/null | grep -q GNU || R=2; }
  else
    cat "$P" || false; R=$?; [ "$R" = 0 ] || R=2
  fi
  echo "$R" > "$T/s"
} | tee "$T/f"
wait
echo "sha256 $(cat "$T/h") $(cat "$T/s") $K" >&2
"#;

/// Writes stdin to `$1` on the device and checks it against the hash `$2`.
/// `$3` is the name when `$1` is a folder, `$4` a stamp for the old file,
/// `$5` the rights of a new one.
const WRITE: &str = r#"P=$1
H() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c 1-64; }
no() { echo "$1; nothing was changed" >&2; exit 6; }
umask 077
[ -d "$P" ] && P="${P%/}/$3"
F=$(dirname "$P")
[ -d "$F" ] || no "there is no folder $F on the device"
[ -d "$P" ] && no "$P is a folder"
[ -L "$P" ] && no "$P is a link: give the path of the file itself"
N=$(mktemp "$F/.copy.XXXXXX") || no "no file could be made in $F"
trap 'rm -f "$N" "$N.new"' EXIT
cat > "$N"
[ "$(H < "$N")" = "$2" ] || no "what arrived is not what was sent"
if [ -e "$P" ]; then
  # the new one gets the owner and the rights of the old one
  B="$P.before-$4"
  [ ! -e "$B" ] && cp -p "$P" "$B" || no "the old file could not be kept"
  cp -p "$P" "$N.new" && cat "$N" > "$N.new" && [ "$(H < "$N.new")" = "$2" ] || { rm -f "$B"; no "no room for it"; }
  mv -f "$N.new" "$P" || no "it could not be put in place"
  echo "the file that was there is kept as $B"
else
  # rights as on ARCADE, owner as the folder
  chmod "$5" "$N" && chown "$(ls -ldn "$F" | awk '{ print $3 ":" $4 }')" "$N" && mv "$N" "$P" || no "it could not be put in place"
fi
echo "copied and checked: $P on the device"
"#;

/// On ARCADE, device to ARCADE. Before it: `P` the path there, `TO` the
/// wanted path here or nothing (then `~/files/<device>/name-DATE.ext`, or
/// `name-DATE.tar.gz` for a folder), `DEV` the device's id, `FILES` the files
/// folder ([`files::FILES_DIR`], also where `upload {path}` reads), and `far`.
const FETCH: &str = r#"umask 077
N=$(basename "$P"); [ "$N" = / ] && N=root
D=$(date +%Y-%m-%d-%H%M%S)
W=${TO:-$HOME/$FILES/$DEV/$N}
there() { echo "there is something at $1 on ARCADE already; give another arcade_path" >&2; exit 3; }
[ -z "$TO" ] || { [ ! -e "$W" ] && [ ! -L "$W" ]; } || there "$W"
mkdir -p "$(dirname "$W")" || exit 5
X=$(mktemp -d "$(dirname "$W")/.copy.XXXXXX") || exit 5
trap 'rm -rf "$X"' EXIT
far > "$X/part" 2> "$X/log" < /dev/null
RC=$?
read -r _ WANT ST KIND <<X
$(grep '^sha256 ' "$X/log" | tail -n 1)
X
grep -v '^sha256 ' "$X/log" | tail -n 20 >&2
[ "$RC" = 4 ] && exit 4 # not there on the device: the caller says so
[ "$RC" = 0 ] && [ -n "$WANT" ] && [ "${ST:-9}" -le 1 ] || { echo "the copy is not complete; nothing was kept" >&2; exit 1; }
sync "$X/part"
[ "$(sha256sum < "$X/part" | cut -c 1-64)" = "$WANT" ] || { echo "what landed is not what was sent; nothing was kept" >&2; exit 6; }
# FT-796: the date goes before the extension, so the name still opens
T=$W
if [ -z "$TO" ]; then
  if [ "$KIND" = folder ]; then E=.tar.gz; B=$W
  else
    case "$N" in
      ?*.tar.gz|?*.tar.bz2|?*.tar.xz|?*.tar.zst) E=.tar.${N##*.tar.} ;;
      ?*.*) E=.${N##*.} ;;
      *) E= ;;
    esac
    B=${W%"$E"}
  fi
  T=$B-$D$E
fi
# ln never writes over a file that is there
ln -T "$X/part" "$T" || there "$T"
[ "$ST" = 0 ] || echo "note: some files changed while they were read"
echo "copied and checked: $T on ARCADE ($KIND, $(stat -c %s "$T") bytes, sha256 $WANT)"
"#;

/// On ARCADE, ARCADE to device. Before it: `FROM` the file here, and `far`.
const SEND: &str = r#"set -o pipefail
sudo -n test -f "$FROM" || { echo "no such file on ARCADE: $FROM (pack a folder with tar first)" >&2; exit 4; }
WANT=$(sudo -n cat "$FROM" | sha256sum | cut -c 1-64) || exit 5
MODE=$(sudo -n stat -L -c %a "$FROM") || exit 5
sudo -n cat "$FROM" | far
"#;

/// The whole job for ARCADE's shell. `ssh` is the quoted line to the device.
fn script(ssh: &str, m: &Machine, path: &str, here: &str, to_arcade: bool) -> String {
    // claude's login has sudo; a device whose login is root may not know it
    let there = |s: &str| {
        format!(
            "$(command -v sudo) sh -c {} copy {}",
            quoted(s),
            quoted(path)
        )
    };
    if to_arcade {
        format!(
            "P={}\nTO={}\nDEV={}\nFILES={}\nfar() {{ sudo -n {ssh} {}; }}\n{FETCH}",
            quoted(path),
            quoted(here),
            quoted(&m.id),
            quoted(files::FILES_DIR),
            quoted(&there(READ)),
        )
    } else {
        let name = here.rsplit('/').next().unwrap_or("file");
        // the hash and the stamp are known only when the job runs
        format!(
            "FROM={}\nfar() {{ sudo -n {ssh} {}\" $WANT \"{}\" $(date +%Y-%m-%d-%H%M%S)-$$ $MODE\"; }}\n{SEND}",
            quoted(here),
            quoted(&there(WRITE)),
            quoted(&quoted(name)),
        )
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The `device_copy` tool.
    pub(crate) fn device_copy(&self, args: &Value, who: &Ident) -> CallToolResult {
        if let Some(r) = self.device_door(who, Scope::Shell) {
            return r;
        }
        let actor = match self.writer("device_copy", who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let bad = |m: &str| error("invalid_argument", m, json!({}), &[]);
        // FT-2027: text from the caller, not a file that is on ARCADE
        if !args["text"].is_null() {
            return self.inbox_put(args, &actor);
        }
        let get = |k: &str| args[k].as_str().filter(|s| !s.trim().is_empty());
        let (Some(name), Some(path), Some(why)) = (get("device"), get("path"), get("why")) else {
            return bad(
                "a copy needs device, path (on the device) and why; or to: device with filename and text",
            );
        };
        let here = get("arcade_path").unwrap_or("");
        let to_arcade = args["to"] == "arcade";
        if !to_arcade && here.is_empty() {
            return bad("to the device: arcade_path names the file on ARCADE");
        }
        // FT-790: store what landed as a blob, and say how to attach it
        let attach = get("attach").map(str::trim);
        let keep = args["store_blob"] == true || attach.is_some();
        let named = get("filename");
        if keep {
            if !to_arcade {
                return bad("store_blob and attach are for copies to ARCADE (to: arcade)");
            }
            if self.uploads.is_none() {
                return error(
                    "not_supported",
                    "this server has no blob store, so store_blob cannot keep the copy",
                    json!({}),
                    &[],
                );
            }
            if attach.is_some_and(|a| a.len() > 40 || a.contains(char::is_whitespace)) {
                return bad("attach is one item id, like FT-12");
            }
            if let Some(n) = named
                && let Err(e) = flynnos_links::filename_ok(n)
            {
                return bad(&format!("filename {n:?} is not one plain name: {e}"));
            }
        }
        if [path, here]
            .iter()
            .any(|p| !p.is_empty() && (!p.starts_with('/') || p.chars().any(char::is_control)))
        {
            return bad("paths are whole ones, like /home/claude/notes.txt");
        }
        let m = match self.find_device(name) {
            Ok(m) => m,
            Err(r) => return r,
        };
        if let Some(r) = self.not_a_shell(&m) {
            return r;
        }
        let Some(home) = self.arcade_home() else {
            return error(
                "illegal_state",
                "ARCADE itself is not on the device list (a ready device with the address localhost), and copies run there",
                json!({}),
                &[],
            );
        };
        if home.id == m.id {
            return bad("that is ARCADE itself: copy there with device run and cp");
        }
        let root = files::root_shown(&home.login);
        if keep && !here.is_empty() && !here.starts_with(&format!("{root}/")) {
            return bad(&format!(
                "store_blob reads only from ARCADE's files folder {root}: leave arcade_path out, or put it under that folder"
            ));
        }
        let reach = self.reach.as_ref().expect("checked by the door");
        let ssh = match reach.line(&m, self.tron.reader().now_ms()) {
            Ok(l) => l,
            Err(f) => return self.trouble(&m, None, &f),
        };
        let label = if to_arcade {
            let to = if here.is_empty() {
                "its files folder"
            } else {
                here
            };
            format!("copy {}:{path} to ARCADE:{to}", m.id)
        } else {
            format!("copy ARCADE:{here} to {}:{path}", m.id)
        };
        let ran = self.tron.device_run(
            &self.principal(&actor),
            reach,
            &home,
            Command {
                text: &script(&ssh, &m, path, here, to_arcade),
                label: Some(&label),
                why,
                wait_s: num(args, "wait_s", 30).min(45),
                limit_s: num(args, "limit_min", 240).clamp(1, 1440) * 60,
                bytes: 4000,
            },
        );
        match ran {
            Err(e) => error(
                "unavailable",
                format!("the copy could not be recorded ({e}), so it did not start"),
                json!({"device": m.id}),
                &[],
            ),
            Ok((no, Ok(j))) => {
                // FT-965: the job runs on ARCADE, but the copy is of `m`
                if let Some(r) = copy_refused(&j, no, &m.id) {
                    return r;
                }
                let mut out = job_json(&m.id, no, &j);
                out["runs_on"] = json!(home.id);
                out["from"] = json!(if to_arcade { m.id.as_str() } else { "ARCADE" });
                out["to"] = json!(if to_arcade { "ARCADE" } else { m.id.as_str() });
                if keep {
                    let want = Keep {
                        attach,
                        name: named,
                        from: path,
                        dev: &m.id,
                        to: here,
                    };
                    self.keep_copy(&mut out, &j, no, &want, &actor, who);
                }
                read_ok(out)
            }
            Ok((no, Err(f))) => self.trouble(&home, Some(no), &f),
        }
    }
}

/// A copy that ended with the script's own "no" (FT-965): an error with
/// its code and a next step, not a job that is `ok: false` with the reason
/// only in stderr. `None` for anything else (done, running, or a failure a
/// look at the job explains).
fn copy_refused(j: &JobReport, no: u64, dev: &str) -> Option<CallToolResult> {
    if j.state != JobState::Done {
        return None;
    }
    let said = j.stderr.trim().lines().last().unwrap_or("").to_owned();
    let (code, next) = match j.exit? {
        3 => (
            "conflict",
            json!([{"tool": "device_copy",
                "why": "ARCADE files are never overwritten: send it again with another arcade_path, or leave arcade_path out for a dated name"}]),
        ),
        4 => {
            // the script says which side lacks it
            let on = if said.starts_with("no such file on ARCADE") {
                "ARCADE"
            } else {
                dev
            };
            (
                "not_found",
                json!([{"tool": "device", "args": {"do": "run", "device": on, "command": "ls -la <the folder>", "why": "find the path"},
                    "why": format!("the path is not there: look for it on {on}")}]),
            )
        }
        _ => return None,
    };
    Some(error(
        code,
        if said.is_empty() {
            "the copy was refused".to_owned()
        } else {
            said
        },
        json!({"device": dev, "job": job_id(no), "exit": j.exit, "untrusted_device_data": true,
            "legal_next": next}),
        &[],
    ))
}

/// What `store_blob` was asked for.
struct Keep<'a> {
    attach: Option<&'a str>,
    /// The name to show; else the device file's own name.
    name: Option<&'a str>,
    /// The path on the device.
    from: &'a str,
    /// The device's id, `DV-3`.
    dev: &'a str,
    /// The arcade_path asked for, or "".
    to: &'a str,
}

/// Where a finished copy landed on ARCADE, from its last line.
fn landed(stdout: &str) -> Option<&str> {
    stdout.lines().rev().find_map(|l| {
        l.strip_prefix("copied and checked: ")?
            .rsplit_once(" on ARCADE (")
            .map(|(p, _)| p)
    })
}

/// The name a kept copy is shown under: the one given, else the device
/// file's name (a folder's with `.tar.gz`), else the name it landed under,
/// else `copy-J-41` (FT-804).
fn shown_name(want: &Keep<'_>, at: &str, job: &str) -> String {
    if let Some(n) = want.name {
        return n.to_owned();
    }
    let last = |p: &str| {
        p.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_owned()
    };
    let mut n = last(want.from);
    if at.ends_with(".tar.gz") && !n.ends_with(".tar.gz") {
        n.push_str(".tar.gz");
    }
    let ok = |n: &str| flynnos_links::filename_ok(n).is_ok();
    if ok(&n) {
        return n;
    }
    let n = last(at);
    if ok(&n) { n } else { format!("copy-{job}") }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// `store_blob`: once the copy is done, read what landed from ARCADE's
    /// files folder and store it, recorded under the copy's job, and give
    /// the exact `plan` call that attaches it (attach is a plan op).
    fn keep_copy(
        &self,
        out: &mut Value,
        j: &JobReport,
        no: u64,
        want: &Keep<'_>,
        actor: &flynnos_items::model::Actor,
        who: &Ident,
    ) {
        let at = (j.state == JobState::Done && j.exit == Some(0))
            .then(|| landed(&j.stdout))
            .flatten();
        let Some(at) = at else {
            out["store_blob"] = if j.state == JobState::Running {
                json!({"stored": false, "hint": "the copy is still running, so nothing is stored yet: when device check says it is done, send upload {\"files\":[{\"path\":\"<the path in its output>\"}]} to store it"})
            } else {
                json!({"stored": false, "hint": "the copy did not finish, so nothing was stored"})
            };
            return;
        };
        let name = shown_name(want, at, &job_id(no));
        let key = format!("device-copy-{}", job_id(no));
        // FT-804: only the files folder is read; say so plainly. A copy with
        // no arcade_path lands in <home>/files/<device>/ (the home folder is
        // the system's, so only that end of it is known here)
        let root = self.arcade_home().map_or_else(
            || files::root_shown("claude"),
            |h| files::root_shown(&h.login),
        );
        let under = at.starts_with(&format!("{root}/"))
            || (want.to.is_empty() && at.contains(&format!("/{}/{}/", files::FILES_DIR, want.dev)));
        if !under || at.split('/').any(|p| p == ".." || p == ".") {
            out["store_blob"] = json!({"stored": false, "code": "invalid_argument",
                "message": format!("the copy landed at {at}, outside ARCADE's files folder {root}, so it was not stored: store_blob reads only from that folder")});
            return;
        }
        let row = self
            .arcade_file(at, who, u64::MAX)
            .and_then(|b| self.store_one(&self.principal(actor), b, &name, &key));
        match row {
            Ok(row) => {
                let blob = row["blob"].clone();
                out["store_blob"] = json!({"stored": true, "blob": row});
                match want.attach {
                    Some(id) => {
                        out["next_call"] = json!({"tool": "plan", "arguments": {"ops": [
                            {"op": "attach", "id": id, "blob": blob, "filename": name}]}});
                        out["hint"] = json!(format!(
                            "stored; attaching goes through plan then apply: send next_call, then apply its plan_id to put it on {id}"
                        ));
                    }
                    None => {
                        out["hint"] = json!(
                            "stored; attach it with plan {\"ops\":[{\"op\":\"attach\",\"id\":\"FT-1\",\"blob\":\"<blob>\"}]}, then apply"
                        );
                    }
                }
            }
            Err((code, m)) => {
                out["store_blob"] = json!({"stored": false, "code": code, "message": m,
                    "retry": {"tool": "upload", "arguments": {"files": [{"path": at, "filename": name}], "idempotency_key": key}}});
            }
        }
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    fn ended(exit: i32, stderr: &str) -> JobReport {
        JobReport {
            state: JobState::Done,
            exit: Some(exit),
            stdout: String::new(),
            stderr: stderr.into(),
            stdout_bytes: 0,
            stdout_shown: 0,
            stderr_bytes: stderr.len(),
            stderr_shown: stderr.len(),
            held_back: false,
        }
    }

    #[test]
    fn a_taken_arcade_path_is_a_conflict_with_a_next_step() {
        let r = copy_refused(
            &ended(
                3,
                "there is something at /x on ARCADE already; give another arcade_path\n",
            ),
            7,
            "DV-13",
        )
        .expect("an error");
        let sc = r.structured_content.unwrap();
        assert_eq!(sc["error"]["code"], "conflict", "{sc}");
        assert_eq!(sc["error"]["device"], "DV-13", "{sc}");
        assert_eq!(sc["error"]["job"], "J-7", "{sc}");
        assert!(
            sc["error"]["message"].as_str().unwrap().contains("already"),
            "{sc}"
        );
        assert!(
            sc["error"]["legal_next"][0]["why"]
                .as_str()
                .unwrap()
                .contains("arcade_path")
        );
        assert_eq!(
            copy_refused(&ended(4, "no such file"), 7, "DV-13")
                .unwrap()
                .structured_content
                .unwrap()["error"]["code"],
            "not_found"
        );
        let r = copy_refused(&ended(4, "no such file on ARCADE: /x\n"), 7, "DV-13").unwrap();
        assert_eq!(
            r.structured_content.unwrap()["error"]["legal_next"][0]["args"]["device"],
            "ARCADE"
        );
        assert!(copy_refused(&ended(0, ""), 7, "DV-13").is_none());
        assert!(copy_refused(&ended(1, "the copy is not complete"), 7, "DV-13").is_none());
    }

    fn keep<'a>(name: Option<&'a str>, from: &'a str) -> Keep<'a> {
        Keep {
            attach: None,
            name,
            from,
            dev: "DV-3",
            to: "",
        }
    }

    #[test]
    fn a_kept_copy_always_gets_a_plain_name() {
        let at = "/home/claude/files/DV-3/notes-2026-12-15-175213.md";
        assert_eq!(
            shown_name(&keep(None, "/srv/notes.md"), at, "J-4"),
            "notes.md"
        );
        assert_eq!(
            shown_name(&keep(Some("n.md"), "/srv/notes.md"), at, "J-4"),
            "n.md"
        );
        // a folder is shown packed
        let tgz = "/home/claude/files/DV-3/conf-2026-12-15-175213.tar.gz";
        assert_eq!(
            shown_name(&keep(None, "/etc/conf/"), tgz, "J-4"),
            "conf.tar.gz"
        );
        // a name that cannot be shown falls back to the landed one, then the job
        let odd = "/srv/evil\u{202e}dm.exe";
        assert_eq!(
            shown_name(&keep(None, odd), at, "J-4"),
            "notes-2026-12-15-175213.md"
        );
        let odd_at = "/home/claude/files/DV-3/evil\u{202e}dm-2026-12-15-175213.exe";
        assert_eq!(shown_name(&keep(None, odd), odd_at, "J-4"), "copy-J-4");
    }
}

// the ARCADE side uses GNU tools, as ARCADE has
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Command as Run;

    /// Runs a copy with a "device" that is a shell on this machine, and with
    /// a `sudo` that only runs what it is given.
    fn run(dir: &std::path::Path, path: &str, here: &str, to_arcade: bool) -> (i32, String) {
        let m = Machine {
            id: "DV-3".into(),
            name: "bench".into(),
            addresses: vec![],
            port: 22,
            login: "claude".into(),
            host_keys: vec![],
        };
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (n, s) in [
            ("sudo", "#!/bin/sh\n[ \"$1\" = -n ] && shift\nexec \"$@\"\n"),
            ("fakessh", "#!/bin/sh\nexec sh -c \"$1\"\n"),
        ] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(bin.join(n), s).unwrap();
            std::fs::set_permissions(bin.join(n), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let o = Run::new("bash")
            .arg("-c")
            .arg(script("fakessh", &m, path, here, to_arcade))
            .env("HOME", dir)
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }

    fn fresh(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("copy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_path_missing_on_the_device_ends_with_its_own_code() {
        let d = fresh("missing");
        let p = |s: &str| d.join(s).display().to_string();
        let (c, says) = run(&d, &p("nothing"), &p("kept"), true);
        assert_eq!(c, 4, "{says}");
        assert!(
            says.trim_end().ends_with(&format!(
                "no such file or folder on the device: {}",
                p("nothing")
            )),
            "{says}"
        );
        assert!(!d.join("kept").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_copy_there_and_back_is_the_same() {
        let d = fresh("both");
        let p = |s: &str| d.join(s).display().to_string();
        let odd = "it's a \"file\" $HOME";
        std::fs::write(d.join(odd), b"\x00\xff synthetic").unwrap();
        let (c, says) = run(&d, &p(odd), &p("kept"), true);
        assert!(c == 0 && says.contains("copied and checked"), "{says}");
        assert_eq!(
            std::fs::read(d.join("kept")).unwrap(),
            b"\x00\xff synthetic"
        );
        // never over something that is there
        let (c, says) = run(&d, &p(odd), &p("kept"), true);
        assert!(c == 3, "{says}");
        // a folder, to the device's own folder
        std::fs::create_dir_all(d.join("conf/sub")).unwrap();
        std::fs::write(d.join("conf/sub/x"), "x").unwrap();
        let (c, says) = run(&d, &p("conf"), "", true);
        assert!(
            c == 0 && says.contains(".tar.gz on ARCADE (folder"),
            "{says}"
        );
        assert_eq!(std::fs::read_dir(d.join("files/DV-3")).unwrap().count(), 1);
        // FT-796: the date goes before the extension
        for (src, stem, ext) in [
            ("kora-design-v2.md", "kora-design-v2-", ".md"),
            ("pack.tar.gz", "pack-", ".tar.gz"),
            ("Makefile", "Makefile-", ""),
            (".bashrc", ".bashrc-", ""),
        ] {
            std::fs::write(d.join(src), "synthetic").unwrap();
            let (c, says) = run(&d, &p(src), "", true);
            assert_eq!(c, 0, "{says}");
            let got: Vec<String> = std::fs::read_dir(d.join("files/DV-3"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(stem) && n.len() == stem.len() + 17 + ext.len())
                .collect();
            assert_eq!(got.len(), 1, "{src}: {got:?}");
            assert!(got[0].ends_with(ext), "{src}: {got:?}");
            assert!(says.contains(&got[0]), "{says}");
        }
        // back: the old file is kept
        std::fs::write(d.join("there"), "old").unwrap();
        let (c, says) = run(&d, &p("there"), &p(odd), false);
        assert!(c == 0 && says.contains("is kept as"), "{says}");
        assert_eq!(
            std::fs::read(d.join("there")).unwrap(),
            b"\x00\xff synthetic"
        );
        // into a folder, under its own name
        let (c, says) = run(&d, &p("conf"), &p(odd), false);
        assert!(c == 0 && d.join("conf").join(odd).exists(), "{says}");
        // a link to a folder is the folder; a neighbour's name is never used
        std::os::unix::fs::symlink(d.join("conf"), d.join("lnk")).unwrap();
        std::fs::write(d.join("l.tgz.log"), "mine").unwrap();
        assert_eq!(run(&d, &p("lnk"), &p("l.tgz"), true).0, 0);
        let t = Run::new("tar")
            .arg("tzf")
            .arg(d.join("l.tgz"))
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&t.stdout).contains("conf/sub/x"));
        assert_eq!(std::fs::read(d.join("l.tgz.log")).unwrap(), b"mine");
        // a new file keeps its rights, a link is not written through
        let mode = |f: &str| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(d.join(f)).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode("kept"), 0o600);
        assert_eq!(run(&d, &p("new"), &p("kept"), false).0, 0);
        assert_eq!(mode("new"), 0o600);
        std::os::unix::fs::symlink(d.join("new"), d.join("l2")).unwrap();
        assert_ne!(run(&d, &p("l2"), &p(odd), false).0, 0);
        let left = std::fs::read_dir(&d)
            .unwrap()
            .filter(|e| {
                let n = e.as_ref().unwrap().file_name();
                n.to_string_lossy().starts_with(".copy")
            })
            .count();
        assert_eq!(left, 0);
        // what is not there
        assert_ne!(run(&d, &p("nothing"), &p("k2"), true).0, 0);
        assert!(!d.join("k2").exists());
        assert_ne!(run(&d, &p("there"), &p("nothing"), false).0, 0);
        std::fs::remove_dir_all(d).unwrap();
    }
}
