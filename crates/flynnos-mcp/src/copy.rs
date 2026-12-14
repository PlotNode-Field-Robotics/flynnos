//! The `device_copy` tool (HydraP0id, FT-729): one file or folder from a
//! device to ARCADE, or one file from ARCADE to a device.
//!
//! A copy is an ordinary job on ARCADE, which is on the device list itself:
//! it pipes the bytes through `ssh` and compares both ends' SHA-256 after
//! they landed. So a copy can take as long as it needs, outlives a restart
//! of FlynnOS, and is checked and stopped like any other job.

use crate::core::{Core, Ident};
use crate::reach::{job_json, num, ready_machines};
use crate::result::{error, read_ok};
use flynnos_devices::plugin::Scope;
use flynnos_devices::reach::{Machine, quoted};
use flynnos_tron::interim::reach::Command;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};

/// Reads `$1` on the device: the bytes go to stdout, and
/// `sha256 HASH STATUS file|folder` to stderr. A folder comes as a .tar.gz.
const READ: &str = r#"P=$1
[ -e "$P" ] || { echo "no such file or folder on the device: $P" >&2; exit 4; }
H() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c 1-64; }
T=$(mktemp -d) || exit 5
trap 'rm -rf "$T"' EXIT
mkfifo "$T/f"
H < "$T/f" > "$T/h" &
K=file; [ -d "$P" ] && K=folder
{
  if [ "$K" = folder ]; then
    tar -czf - -C "$(dirname "$P")" "./$(basename "$P")"; echo $? > "$T/s"
  else
    cat "$P"; [ $? = 0 ] && echo 0 > "$T/s" || echo 2 > "$T/s"
  fi
} | tee "$T/f"
wait
echo "sha256 $(cat "$T/h") $(cat "$T/s") $K" >&2
"#;

/// Writes stdin to `$1` on the device and checks it against the hash `$2`.
/// `$3` is the name when `$1` is a folder, `$4` a stamp for the old file.
const WRITE: &str = r#"P=$1
H() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi | cut -c 1-64; }
umask 022
[ -d "$P" ] && P="${P%/}/$3"
mkdir -p "$(dirname "$P")" || exit 5
trap 'rm -f "$P.part"' EXIT
cat > "$P.part"
[ "$(H < "$P.part")" = "$2" ] || { echo "what arrived is not what was sent; nothing was changed" >&2; exit 6; }
if [ -e "$P" ]; then
  cp -p "$P" "$P.before-$4" || exit 5
  cat "$P.part" > "$P"
  echo "the file that was there is kept as $P.before-$4"
else
  mv "$P.part" "$P"
fi
[ "$(H < "$P")" = "$2" ] || { echo "the file on the device is not right" >&2; exit 6; }
echo "copied and checked: $P on the device"
"#;

/// On ARCADE, device to ARCADE. Before it: `P` the path there, `TO` the
/// wanted path here or nothing, `DEV` the device's id, and `far`.
const FETCH: &str = r#"umask 077
N=$(basename "$P"); [ "$N" = / ] && N=root
W=${TO:-$HOME/files/$DEV/$N-$(date +%Y-%m-%d-%H%M%S)}
mkdir -p "$(dirname "$W")" || exit 5
trap 'rm -f "$W.part" "$W.log"' EXIT
far > "$W.part" 2> "$W.log" < /dev/null
RC=$?
read -r _ WANT ST KIND <<X
$(grep '^sha256 ' "$W.log" | tail -n 1)
X
grep -v '^sha256 ' "$W.log" | tail -n 20 >&2
[ "$RC" = 0 ] && [ -n "$WANT" ] && [ "${ST:-9}" -le 1 ] || { echo "the copy failed; nothing was kept" >&2; exit 1; }
sync "$W.part"
[ "$(sha256sum < "$W.part" | cut -c 1-64)" = "$WANT" ] || { echo "what landed is not what was sent; nothing was kept" >&2; exit 6; }
T=$W; [ -z "$TO" ] && [ "$KIND" = folder ] && T=$W.tar.gz
[ ! -e "$T" ] || { echo "there is something at $T on ARCADE already; give another arcade_path" >&2; exit 3; }
mv "$W.part" "$T"
[ "$ST" = 0 ] || echo "note: some files changed while they were read"
echo "copied and checked: $T on ARCADE ($KIND, $(stat -c %s "$T") bytes, sha256 $WANT)"
"#;

/// On ARCADE, ARCADE to device. Before it: `FROM` the file here, and `far`.
const SEND: &str = r#"set -o pipefail
sudo -n test -f "$FROM" || { echo "no such file on ARCADE: $FROM (pack a folder with tar first)" >&2; exit 4; }
WANT=$(sudo -n cat "$FROM" | sha256sum | cut -c 1-64) || exit 5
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
            "P={}\nTO={}\nDEV={}\nfar() {{ sudo -n {ssh} {}; }}\n{FETCH}",
            quoted(path),
            quoted(here),
            quoted(&m.id),
            quoted(&there(READ)),
        )
    } else {
        let name = here.rsplit('/').next().unwrap_or("file");
        // the hash and the stamp are known only when the job runs
        format!(
            "FROM={}\nfar() {{ sudo -n {ssh} {}\" $WANT \"{}\" $(date +%Y-%m-%d-%H%M%S)\"; }}\n{SEND}",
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
        let get = |k: &str| args[k].as_str().filter(|s| !s.trim().is_empty());
        let (Some(name), Some(path), Some(why)) = (get("device"), get("path"), get("why")) else {
            return bad("a copy needs device, path (on the device) and why");
        };
        let here = get("arcade_path").unwrap_or("");
        let to_arcade = args["to"] == "arcade";
        if !to_arcade && here.is_empty() {
            return bad("to the device: arcade_path names the file on ARCADE");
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
        let home = self.store.read(|v, _| {
            ready_machines(v)
                .into_iter()
                .find(|m| m.addresses.iter().any(|a| a == "localhost"))
        });
        let Some(home) = home else {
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
            Ok((no, Ok(j))) => read_ok(job_json(&home.id, no, &j)),
            Ok((no, Err(f))) => self.trouble(&home, Some(no), &f),
        }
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
        // what is not there
        assert_ne!(run(&d, &p("nothing"), &p("k2"), true).0, 0);
        assert!(!d.join("k2").exists());
        assert_ne!(run(&d, &p("there"), &p("nothing"), false).0, 0);
        std::fs::remove_dir_all(d).unwrap();
    }
}
