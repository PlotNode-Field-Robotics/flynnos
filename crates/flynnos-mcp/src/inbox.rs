//! `device_copy` with `text` (FT-2027): a small plain text file from the
//! caller into `~/FlynnOS-inbox` on a device. The record is written first;
//! the text goes on stdin to a fixed program and is not kept here.

use crate::core::Core;
use crate::reach::text as field;
use crate::result::{error, read_ok};
use flynnos_devices::inbox::{self, Said};
use flynnos_devices::reach::{Failed, Machine, Trouble, quoted};
use flynnos_items::canon::sha256_hex;
use flynnos_items::model::Actor;
use flynnos_tron::interim::reach::{JobOf, NEVER_SENT, NOT_STARTED, UNKNOWN, job_id};
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::time::Duration;

/// How long one small file may take.
const WAIT: Duration = Duration::from_secs(40);

fn look(dev: &str) -> Value {
    json!({"tool": "device", "arguments": {"do": "run", "device": dev,
        "command": format!("ls -l ~/{}", inbox::FOLDER), "why": "see whether the file arrived"}})
}

/// A put as `device check` and `stop` see it: only the record, since the
/// device keeps no job of it. One with no outcome is unknown.
pub(crate) fn put_json(no: u64, j: &JobOf) -> Value {
    let unknown = j.state == UNKNOWN || j.state == "running";
    let mut o = json!({"device": j.device, "job": job_id(no),
        "state": if unknown { UNKNOWN } else { j.state.as_str() },
        "ok": if unknown { Value::Null } else { json!(j.ok) },
        "command": j.command,
        "hint": "a file put has no job on the device: this is the record"});
    if let Some(s) = &j.summary {
        o["summary"] = json!(s);
    }
    if unknown {
        o["next_call"] = look(&j.device);
    }
    o
}

/// The command that removes what was put, only while it is unchanged.
fn undo(path: &str, sha256: &str) -> String {
    let p = quoted(path);
    format!(
        "h=$( {{ sha256sum {p} 2>/dev/null || shasum -a 256 {p}; }} | cut -c 1-64); [ \"$h\" = {sha256} ] && rm {p} || {{ echo 'not removed: missing or changed'; exit 1; }}"
    )
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Why `m` may take no file from here.
    fn no_inbox(&self, m: &Machine) -> Option<CallToolResult> {
        let home = self.arcade_home();
        let loopback = |a: &String| {
            a.eq_ignore_ascii_case("localhost")
                || a.parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        };
        let arcade = home
            .is_some_and(|h| h.id == m.id || h.host_keys.iter().any(|k| m.host_keys.contains(k)))
            || m.addresses.iter().any(loopback);
        // Home Assistant's key names its device, whatever the record says
        let holds_ha_key = self.ha_key.as_deref().is_some_and(
            |k| !matches!(flynnos_ha::key_owner(k), Ok(o) if o.as_ref() != Some(&m.id)),
        );
        let why = if arcade {
            Some("it is ARCADE itself")
        } else if holds_ha_key {
            Some("it may be the device Home Assistant's key is for")
        } else {
            self.store.read(|v, _| {
                let it = v.items.values().find(|it| {
                    it.kind == flynnos_records::kinds::DEVICE
                        && flynnos_items::ids::display(it.id) == m.id
                });
                let Some(it) = it else {
                    return Some("its record is gone");
                };
                // not the host keys: random letters can spell anything
                let record = [
                    "name",
                    "job",
                    "system",
                    "notes",
                    "plugin",
                    "config_id",
                    "tags",
                    "addresses",
                ]
                .iter()
                .filter_map(|f| it.fields.get(*f))
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join(" ");
                inbox::device_problem(field(it, "system"), &record)
            })
        };
        why.map(|why| {
            error(
                "not_permitted",
                format!(
                    "{} ({}) takes no text file: {why}. Nothing was sent",
                    m.name, m.id
                ),
                json!({"device": m.id}),
                &[],
            )
        })
    }

    /// `device_copy` with `text`. The caller has passed the device door and
    /// may write.
    pub(crate) fn inbox_put(&self, args: &Value, actor: &Actor) -> CallToolResult {
        let bad = |m: String| error("invalid_argument", m, json!({}), &[]);
        let get = |k: &str| args[k].as_str().filter(|s| !s.trim().is_empty());
        let (Some(device), Some(name), Some(why), Some(text)) = (
            get("device"),
            get("filename"),
            get("why"),
            args["text"].as_str(),
        ) else {
            return bad("to put text on a device: device, filename, text and why".into());
        };
        if args["to"] != "device"
            || ["path", "arcade_path", "store_blob", "attach"]
                .iter()
                .any(|k| !args[*k].is_null())
        {
            return bad(format!(
                "text goes with to: device and filename only: it always lands in ~/{}",
                inbox::FOLDER
            ));
        }
        if why.chars().count() > 200 {
            return bad("why is at most 200 characters".into());
        }
        // the name is not repeated: it may hold what may not be written down
        let (stem, ending) = match inbox::name_parts(name) {
            Ok(p) => p,
            Err(e) => return bad(format!("filename may not be used: {e}")),
        };
        if let Some(p) = inbox::text_problem(text.as_bytes()) {
            return bad(format!("the file is refused: {p}. Nothing was sent"));
        }
        let reach = self.reach.as_ref().expect("checked by the door");
        let hide = reach.masker();
        if hide.hits(text) || hide.hits(name) {
            return bad(
                "the file is refused: it holds something that looks like a key or token. Nothing was sent or recorded"
                    .into(),
            );
        }
        let m = match self.find_device(device) {
            Ok(m) => m,
            Err(r) => return r,
        };
        if let Some(r) = self.not_a_shell(&m).or_else(|| self.no_inbox(&m)) {
            return r;
        }
        let who = self.principal(actor);
        let hash = sha256_hex(text.as_bytes());
        let size = text.len();
        let no = match self
            .tron
            .device_record_put(&who, reach, &m, name, size, &hash, why)
        {
            Ok(no) => no,
            Err(e) => {
                return error(
                    "unavailable",
                    format!("the copy could not be recorded ({e}), so nothing was sent"),
                    json!({"device": m.id}),
                    &[],
                );
            }
        };
        let note = |ok: Option<bool>, code: &str, summary: &str| {
            self.tron
                .device_note_put(&who, reach, no, ok, code, summary)
                .is_ok()
        };
        let out = reach.feed(
            &m,
            self.tron.reader().now_ms(),
            inbox::command(name, stem, ending, size, &hash),
            text.as_bytes(),
            WAIT,
        );
        let unknown = |why: &str| {
            note(None, UNKNOWN, why);
            error(
                "unavailable",
                format!(
                    "outcome unknown: {why}. The file may or may not be there; look before you send it again"
                ),
                json!({"device": m.id, "job": job_id(no), "state": UNKNOWN,
                    "next_call": look(&m.id)}),
                &[],
            )
        };
        let out = match out {
            Ok(o) => o,
            Err(f) if f.trouble == Trouble::Broke => return unknown(&f.message),
            Err(f) => {
                note(
                    Some(false),
                    NOT_STARTED,
                    &format!("{NEVER_SENT}{}", f.message),
                );
                return self.trouble(&m, Some(no), &Failed { ..f });
            }
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        match inbox::said(&stdout) {
            Said::Nothing => unknown("the device gave no answer"),
            Said::No(said) => {
                let said = hide.text(&said.chars().take(200).collect::<String>());
                note(Some(false), "done", &said);
                error(
                    "illegal_state",
                    format!("{} ({}) wrote no file: {said}", m.name, m.id),
                    json!({"device": m.id, "job": job_id(no), "untrusted_device_data": true}),
                    &[],
                )
            }
            Said::Wrote { sha256, path } if sha256 != hash => {
                let said = hide.text(&format!("the file at {path} is not what was sent"));
                note(Some(false), "done", &said);
                error(
                    "conflict",
                    said,
                    json!({"device": m.id, "job": job_id(no), "untrusted_device_data": true}),
                    &[],
                )
            }
            Said::Wrote { path, .. } => {
                let recorded = note(Some(true), "done", &format!("wrote {path}, sha256 matches"));
                let mut o = json!({"device": m.id, "job": job_id(no), "state": "done", "ok": true,
                    "path": path, "bytes": size, "sha256": hash, "untrusted_device_data": true,
                    "hint": format!("to remove it: undo {} (next_call deletes it only while its hash still matches)", job_id(no)),
                    "next_call": {"tool": "device", "arguments": {"do": "run", "device": m.id,
                        "command": undo(path, &hash), "why": format!("undo {}", job_id(no))}}});
                if !recorded {
                    o["record"] = json!("the outcome could not be written; the intent was");
                }
                read_ok(o)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn undo_removes_only_an_unchanged_file() {
        let d = std::env::temp_dir().join(format!("undo-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("it's a.md");
        let run = |hash: &str| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(undo(&p.display().to_string(), hash))
                .status()
                .unwrap()
                .success()
        };
        std::fs::write(&p, "changed").unwrap();
        assert!(!run(&sha256_hex(b"sent")) && p.exists());
        std::fs::write(&p, "sent").unwrap();
        assert!(run(&sha256_hex(b"sent")) && !p.exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}
