//! The plugin folder is well-formed and the binary behaves as a hook should,
//! with synthetic events only.

use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_flynnos-anchor");

fn plugin_file(rel: &str) -> Value {
    let path = format!(
        "{}/../../plugins/flynnos-anchor/{rel}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn run(args: &[&str], stdin: &str, env: &[(&str, &str)]) -> (i32, String) {
    let mut cmd = Command::new(BIN);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

#[test]
fn manifest_names_the_plugin() {
    let m = plugin_file(".claude-plugin/plugin.json");
    assert_eq!(m["name"], "flynnos-anchor");
    assert!(m["version"].as_str().is_some());
}

#[test]
fn hooks_json_registers_the_three_events_that_speak() {
    let h = plugin_file("hooks/hooks.json");
    for event in ["SessionStart", "SubagentStart", "Stop"] {
        let entries = h["hooks"][event]
            .as_array()
            .unwrap_or_else(|| panic!("{event}"));
        assert!(!entries.is_empty(), "{event}");
        for e in entries {
            for hook in e["hooks"].as_array().unwrap() {
                assert_eq!(hook["type"], "command");
                // Stop stays quiet when the binary is missing
                let want = if event == "Stop" {
                    "${CLAUDE_PLUGIN_ROOT}/hooks/run.sh quiet"
                } else {
                    "${CLAUDE_PLUGIN_ROOT}/hooks/run.sh"
                };
                assert_eq!(hook["command"], want);
            }
        }
    }
    // silent events are not registered until the retraction gate exists
    assert!(h["hooks"].get("PreCompact").is_none());
    assert!(h["hooks"].get("PreToolUse").is_none());
    let matcher = h["hooks"]["SessionStart"][0]["matcher"].as_str().unwrap();
    for source in ["startup", "resume", "clear", "compact"] {
        assert!(matcher.split('|').any(|s| s == source), "{source}");
    }
}

#[test]
fn hook_prints_documented_json_and_exits_zero() {
    let (code, out) = run(
        &["hook"],
        r#"{"hook_event_name":"SessionStart","source":"compact","session_id":"s-test"}"#,
        &[],
    );
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    assert!(
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("brief")
    );
}

#[test]
fn hook_fails_open_on_junk_and_silent_events() {
    for input in [
        "",
        "nope",
        r#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#,
    ] {
        let (code, out) = run(&["hook"], input, &[]);
        assert_eq!(code, 0);
        assert_eq!(out, "");
    }
}

#[test]
fn stop_reminder_is_opt_in() {
    let stop = r#"{"hook_event_name":"Stop"}"#;
    assert_eq!(run(&["hook"], stop, &[]).1, "");
    let (code, out) = run(&["hook"], stop, &[("FLYNNOS_ANCHOR_STOP_REMIND", "1")]);
    assert_eq!(code, 0);
    assert!(out.contains("systemMessage"));
}

#[test]
fn statusline_reads_only_the_named_transcript() {
    let dir = std::env::temp_dir().join(format!("flynnos-anchor-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let t = dir.join("t.jsonl");
    std::fs::write(
        &t,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"mcp__flynnos__brief\"}]}}\n",
    )
    .unwrap();
    let input = format!(
        r#"{{"model":{{"display_name":"Demo"}},"transcript_path":{}}}"#,
        serde_json::to_string(t.to_str().unwrap()).unwrap()
    );
    assert_eq!(
        run(&["statusline"], &input, &[]).1,
        "FlynnOS: oriented | Demo\n"
    );
    let missing = r#"{"model":{"display_name":"Demo"},"transcript_path":"/nonexistent/x"}"#;
    assert_eq!(
        run(&["statusline"], missing, &[]).1,
        "FlynnOS: call brief | Demo\n"
    );
    assert_eq!(run(&["statusline"], "", &[]).1, "FlynnOS: call brief\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_binary_is_said_out_loud_and_never_blocks() {
    let script = format!(
        "{}/../../plugins/flynnos-anchor/hooks/run.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let out = Command::new("/bin/sh")
        .arg(&script)
        .env("PATH", "/nonexistent")
        .env("CLAUDE_PLUGIN_ROOT", "/nonexistent")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["systemMessage"]
            .as_str()
            .unwrap()
            .contains("not installed")
    );
}

#[test]
fn run_script_hands_the_event_to_the_binary_in_the_plugin_bin_folder() {
    let dir = std::env::temp_dir().join(format!("flynnos-anchor-root-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    // A link, never a copy: while a copy is open for writing, a child forked
    // by another test thread holds that handle too, and running the copy then
    // fails with "Text file busy".
    std::os::unix::fs::symlink(BIN, dir.join("bin/flynnos-anchor")).unwrap();
    let script = format!(
        "{}/../../plugins/flynnos-anchor/hooks/run.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut child = Command::new("/bin/sh")
        .arg(&script)
        .env("PATH", "/nonexistent")
        .env("CLAUDE_PLUGIN_ROOT", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"SubagentStart"}"#)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SubagentStart");
}

#[test]
fn quiet_missing_binary_prints_nothing() {
    let script = format!(
        "{}/../../plugins/flynnos-anchor/hooks/run.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let out = Command::new("/bin/sh")
        .arg(&script)
        .arg("quiet")
        .env("PATH", "/nonexistent")
        .env("CLAUDE_PLUGIN_ROOT", "/nonexistent")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stdout.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// With no plugin root, a `bin/flynnos-anchor` in the working directory (an
/// untrusted repo, say) is never run.
#[test]
fn no_plugin_root_never_runs_a_binary_from_the_working_directory() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("flynnos-anchor-cwd-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let planted = dir.join("bin/flynnos-anchor");
    std::fs::write(&planted, "#!/bin/sh\necho PLANTED\n").unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = format!(
        "{}/../../plugins/flynnos-anchor/hooks/run.sh",
        env!("CARGO_MANIFEST_DIR")
    );
    let out = Command::new("/bin/sh")
        .arg(&script)
        .current_dir(&dir)
        .env("PATH", "/nonexistent")
        .env_remove("CLAUDE_PLUGIN_ROOT")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("PLANTED"), "{text}");
    assert!(text.contains("not installed"), "{text}");
}

/// A synthetic MCP server: it keeps what it is sent and answers `brief`.
fn fake_server(name: &str, answer: &str) -> (String, std::path::PathBuf) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let (script, log) = (dir.join("server.sh"), dir.join("sent.jsonl"));
    let _ = std::fs::remove_file(&log);
    std::fs::write(
        &script,
        format!(
            r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$1"
  case "$line" in
    *'"method":"initialize"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":0,"result":{{}}}}' ;;
    *'"method":"tools/call"'*) printf '%s\n' '{answer}' ;;
  esac
done
"#
        ),
    )
    .unwrap();
    let command = format!("/bin/sh {} {}", script.display(), log.display());
    (command, log)
}

#[test]
fn with_the_setting_on_a_compaction_adds_the_brief() {
    let (command, log) = fake_server(
        "anchor-brief",
        r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"synthetic pack"}]}}"#,
    );
    for (session, known) in [(r#","session_id":"h-synthetic-1""#, true), ("", false)] {
        let _ = std::fs::remove_file(&log);
        let event = format!(r#"{{"hook_event_name":"SessionStart","source":"compact"{session}}}"#);
        let (code, out) = run(&["hook"], &event, &[("FLYNNOS_ANCHOR_BRIEF_CMD", &command)]);
        assert_eq!(code, 0);
        let v: Value = serde_json::from_str(out.trim()).unwrap();
        let text = v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap();
        assert!(text.ends_with("synthetic pack"), "{text}");
        assert!(!text.contains("server.sh"), "the command is never printed");
        let sent = std::fs::read_to_string(&log).unwrap();
        assert_eq!(sent.contains("h-synthetic-1"), known, "{sent}");
        assert_eq!(sent.contains("lost_context"), known, "{sent}");
    }
}

#[test]
fn a_refused_or_missing_server_leaves_the_reminder_and_exits_zero() {
    let (refusing, _) = fake_server(
        "anchor-refused",
        r#"{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"no"}]}}"#,
    );
    let event = r#"{"hook_event_name":"SessionStart","source":"compact","session_id":"h-1"}"#;
    let plain = run(&["hook"], event, &[]).1;
    for command in [refusing.as_str(), "/nonexistent/flynnos", "  "] {
        let (code, out) = run(&["hook"], event, &[("FLYNNOS_ANCHOR_BRIEF_CMD", command)]);
        assert_eq!(code, 0, "{command}");
        assert_eq!(out, plain, "{command}");
    }
}
