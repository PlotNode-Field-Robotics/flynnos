//! `flynnos-anchor hook | statusline | version | help`. See the library docs.
//! Hooks fail open: whatever goes wrong, exit 0 and print nothing.

use flynnos_anchor::{COMMANDS, TAIL_BYTES, context, hook_text, statusline, wake};
use std::io::{Read, Seek, SeekFrom, Write};

/// Hook input is small; never read more than this.
const MAX_STDIN: u64 = 1 << 20;

fn usage() -> String {
    let mut s = String::from("usage:\n");
    for (_, synopsis, help) in COMMANDS {
        s.push_str(&format!("  {synopsis}\n      {help}\n"));
    }
    s
}

fn stdin_text() -> String {
    let mut buf = Vec::new();
    let _ = std::io::stdin().take(MAX_STDIN).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// The last `TAIL_BYTES` of a file as text, or `None` if it cannot be read.
fn tail(path: &str) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::new();
    f.take(TAIL_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The hook answer with the brief in it, when the setting is on and `brief`
/// answered; `None` leaves the ordinary reminder.
fn called_brief(stdin: &str) -> Option<String> {
    let command = std::env::var(wake::SETTING).ok()?;
    let input: serde_json::Value = serde_json::from_str(stdin).ok()?;
    let args = wake::brief_args(&input)?;
    let pack = wake::call_brief(&command, &args, wake::DEADLINE)?;
    Some(context("SessionStart", &wake::context_text(&pack, &args)).to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hook") => {
            let remind = std::env::var("FLYNNOS_ANCHOR_STOP_REMIND").as_deref() == Ok("1");
            let stdin = stdin_text();
            if let Some(out) = called_brief(&stdin).or_else(|| hook_text(&stdin, remind)) {
                let _ = writeln!(std::io::stdout(), "{out}");
            }
        }
        Some("statusline") => {
            let input: serde_json::Value =
                serde_json::from_str(&stdin_text()).unwrap_or(serde_json::Value::Null);
            let t = input
                .get("transcript_path")
                .and_then(|p| p.as_str())
                .and_then(tail);
            let _ = writeln!(std::io::stdout(), "{}", statusline(&input, t.as_deref()));
        }
        Some("version" | "--version") => {
            let _ = writeln!(
                std::io::stdout(),
                "flynnos-anchor {}",
                env!("CARGO_PKG_VERSION")
            );
        }
        Some("help" | "--help" | "-h") | None => {
            let _ = write!(std::io::stdout(), "{}", usage());
        }
        Some(other) => {
            eprintln!("flynnos-anchor: unknown command {other:?}\n{}", usage());
            std::process::exit(2);
        }
    }
}
