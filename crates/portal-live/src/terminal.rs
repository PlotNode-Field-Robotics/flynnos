//! The pop-up terminal (M-7): a shell on ARCADE as the owner's own user.
//!
//! PORTAL runs `ssh -tt <host> ...` where `<host>` comes from
//! `[portal.terminal]` in `flynnos.toml` and is passed to `ssh` untouched, so
//! the owner's normal `~/.ssh/config` (user, key, jump hosts, agent) decides
//! everything. This is a different login from the MCP link: that one is
//! `portal`, read-only, forced to `flynnos-mcp`; this one is a person at a
//! shell, so it is never the `flynnos` service user's restricted key.
//!
//! `-tt` makes the *remote* side allocate the pty even though PORTAL itself
//! has none, so no pty code (and no `unsafe`) lives here: output goes through
//! a `vt100` screen model, keys are encoded by [`key_bytes`]. The remote pty
//! is sized once, at open, to the pop-up's grid (`stty`); resizing a running
//! session is not done yet.

use crate::config::CommandSpec;
use flynnos_ui_core::view::Line;
use flynnos_ui_core::{Key, KeyPress, Role, Span, TerminalVm};
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The ssh command for a terminal on `host` with a `cols` x `rows` grid.
///
/// `BatchMode=yes` because PORTAL has no tty for ssh to ask a password or
/// passphrase on (a key in the agent, or an unencrypted one, must work); `--`
/// ends the options so the host can never be read as one; and the host is
/// checked first, whatever called this.
pub fn command(host: &str, cols: u16, rows: u16) -> Result<CommandSpec, String> {
    crate::config::check_host(host).map_err(|e| format!("terminal host {e}"))?;
    Ok(CommandSpec {
        program: "ssh".into(),
        args: vec![
            "-tt".into(),
            "-o".into(),
            "BatchMode=yes".into(),
            "-o".into(),
            "ConnectTimeout=8".into(),
            "-o".into(),
            "ServerAliveInterval=15".into(),
            "--".into(),
            host.into(),
            // size the remote pty, then a login shell (a command given to ssh
            // runs without one)
            format!("stty cols {cols} rows {rows} 2>/dev/null; exec \"$SHELL\" -l"),
        ],
    })
}

/// The bytes a key sends to the shell. `app_cursor` is the screen's
/// application-cursor mode (vim, less): arrows then use `ESC O`.
pub fn key_bytes(k: KeyPress, app_cursor: bool) -> Vec<u8> {
    if k.mods.cmd {
        return Vec::new(); // ⌘ keys belong to PORTAL, not the shell
    }
    let mut out: Vec<u8> = Vec::new();
    if k.mods.alt {
        out.push(0x1b);
    }
    let arrow = |c: char| {
        if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    match k.key {
        Key::Char(c) if k.mods.ctrl => {
            let b = match c.to_ascii_lowercase() {
                'a'..='z' => c.to_ascii_lowercase() as u8 - b'a' + 1,
                ' ' | '@' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '7' | '-' => 0x1f,
                '8' | '?' => 0x7f,
                _ => return Vec::new(),
            };
            out.push(b);
        }
        Key::Char(c) => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        Key::Enter => out.push(b'\r'),
        Key::Esc => out.push(0x1b),
        Key::Tab => out.push(b'\t'),
        Key::BackTab => out.extend_from_slice(b"\x1b[Z"),
        Key::Backspace => out.push(0x7f),
        Key::Up => out.extend(arrow('A')),
        Key::Down => out.extend(arrow('B')),
        Key::Right => out.extend(arrow('C')),
        Key::Left => out.extend(arrow('D')),
    }
    out
}

/// A terminal colour as a theme role. The theme has no ANSI palette, so the
/// sixteen colours fold onto its roles by meaning: red is danger, yellow is
/// warning, the cool colours are the accent, bright black is dim.
fn role_of(c: vt100::Color) -> Role {
    match c {
        vt100::Color::Default => Role::Text,
        vt100::Color::Idx(i) => match i {
            1 | 5 | 9 | 13 => Role::Danger,
            3 | 11 => Role::Warn,
            2 | 4 | 6 | 10 | 12 | 14 => Role::Accent,
            0 => Role::TextMuted,
            8 => Role::TextDim,
            _ => Role::Text,
        },
        vt100::Color::Rgb(..) => Role::Text,
    }
}

/// The screen as theme-role lines, one per grid row.
pub fn lines_of(screen: &vt100::Screen) -> Vec<Line> {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    (0..rows)
        .map(|r| {
            let mut spans: Vec<Span> = Vec::new();
            let mut c = 0;
            while c < cols {
                let Some(cell) = screen.cell(r, c) else { break };
                c += if cell.is_wide() { 2 } else { 1 };
                if cell.is_wide_continuation() {
                    continue;
                }
                let text = if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                };
                // Reverse video (statuslines, selections) has no colour pair
                // here: it shows as bold accent.
                let (role, bold) = if cell.inverse() {
                    (Role::Accent, true)
                } else {
                    (role_of(cell.fgcolor()), cell.bold())
                };
                match spans.last_mut() {
                    Some(l) if l.role == role && l.bold == bold => l.text.push_str(text),
                    _ => spans.push(Span {
                        text: text.to_string(),
                        role,
                        bold,
                    }),
                }
            }
            if let Some(last) = spans.last_mut() {
                let t = last.text.trim_end().len();
                last.text.truncate(t);
            }
            spans.retain(|s| !s.text.is_empty());
            spans
        })
        .collect()
}

/// Turns stderr bytes into text for the screen without splitting a
/// character that arrives in two reads: an incomplete tail is held back
/// until the next chunk. Newlines get a CR (ssh's own messages are plain
/// lines).
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        let mut rest: &[u8] = &self.pending;
        loop {
            match std::str::from_utf8(rest) {
                Ok(t) => {
                    out.push_str(t);
                    rest = &[];
                    break;
                }
                Err(e) => {
                    let (good, bad) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(good).unwrap_or(""));
                    match e.error_len() {
                        // an invalid byte: replace it and go on
                        Some(n) => {
                            out.push('\u{FFFD}');
                            rest = &bad[n..];
                        }
                        // an incomplete character at the end: wait for more
                        None => {
                            rest = bad;
                            break;
                        }
                    }
                }
            }
        }
        self.pending = rest.to_vec();
        out.replace('\n', "\r\n")
    }
}

/// One running terminal session.
pub struct Session {
    child: Child,
    stdin: ChildStdin,
    parser: Arc<Mutex<vt100::Parser>>,
    alive: Arc<AtomicBool>,
    version: Arc<AtomicU64>,
    title: String,
    status: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Session {
    /// Starts `spec` with a `cols` x `rows` screen. `title` and `status` label
    /// the pop-up (`flynn@arcade`, `ssh`).
    pub fn start(
        spec: &CommandSpec,
        title: &str,
        status: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Session, String> {
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            // a Mac app started from the Finder has no TERM
            .env("TERM", "xterm-256color")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", spec.program))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let mut out = child.stdout.take().ok_or("no stdout")?;
        let mut err = child.stderr.take().ok_or("no stderr")?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(
            NonZeroU16::new(rows.max(1)).unwrap_or(NonZeroU16::MIN),
            NonZeroU16::new(cols.max(1)).unwrap_or(NonZeroU16::MIN),
            0,
        )));
        let alive = Arc::new(AtomicBool::new(true));
        let version = Arc::new(AtomicU64::new(1));

        let feed = |parser: &Arc<Mutex<vt100::Parser>>, version: &Arc<AtomicU64>, bytes: &[u8]| {
            parser
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .process(bytes);
            version.fetch_add(1, Ordering::Release);
        };
        // ssh's own messages arrive on stderr as plain lines: give them a CR
        let (p2, v2) = (Arc::clone(&parser), Arc::clone(&version));
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            let mut utf8 = Utf8Stream::default();
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let text = utf8.push(&buf[..n]);
                feed(&p2, &v2, text.as_bytes());
            }
        });
        let (p1, v1, a1) = (
            Arc::clone(&parser),
            Arc::clone(&version),
            Arc::clone(&alive),
        );
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                feed(&p1, &v1, &buf[..n]);
            }
            a1.store(false, Ordering::Release);
            v1.fetch_add(1, Ordering::Release);
        });
        Ok(Session {
            child,
            stdin,
            parser,
            alive,
            version,
            title: title.into(),
            status: status.into(),
        })
    }

    /// Sends a key to the shell.
    pub fn send_key(&mut self, k: KeyPress) {
        let app = self
            .parser
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .screen()
            .application_cursor();
        let bytes = key_bytes(k, app);
        if !bytes.is_empty() {
            let _ = self
                .stdin
                .write_all(&bytes)
                .and_then(|()| self.stdin.flush());
        }
    }

    /// Moves whenever the screen or the session state changed.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn is_live(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// The screen for the pop-up.
    pub fn screen(&self) -> TerminalVm {
        let live = self.is_live();
        let p = self.parser.lock().unwrap_or_else(|e| e.into_inner());
        let s = p.screen();
        let (row, col) = s.cursor_position();
        TerminalVm {
            title: self.title.clone(),
            lines: lines_of(s),
            cursor: (!s.hide_cursor()).then_some((col, row)),
            live,
            status: if live {
                self.status.clone()
            } else {
                "session ended".into()
            },
        }
    }
}

/// What the pop-up shows when no terminal host is configured.
pub fn not_configured() -> TerminalVm {
    let l = |t: &str, r: Role| vec![Span::new(t.to_string(), r)];
    TerminalVm {
        title: "ARCADE".into(),
        lines: vec![
            l("No terminal host is set.", Role::Warn),
            vec![],
            l("Add to ~/.config/flynnos/flynnos.toml:", Role::TextDim),
            vec![],
            l("  [portal.terminal]", Role::Text),
            l(
                "  host = \"arcade\"      # a Host from your ~/.ssh/config",
                Role::Text,
            ),
            vec![],
            l(
                "It opens an ssh session as you, with your own keys and ssh config.",
                Role::TextDim,
            ),
        ],
        cursor: None,
        live: false,
        status: "not set up".into(),
    }
}

/// What the pop-up shows when the session could not start.
pub fn failed(why: &str) -> TerminalVm {
    TerminalVm {
        title: "ARCADE".into(),
        lines: vec![vec![Span::new(why.to_string(), Role::Danger)]],
        cursor: None,
        live: false,
        status: "not started".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> KeyPress {
        KeyPress::parse(s).unwrap()
    }

    #[test]
    fn keys_become_bytes() {
        assert_eq!(key_bytes(k("a"), false), b"a");
        assert_eq!(key_bytes(k("A"), false), b"A");
        assert_eq!(key_bytes(KeyPress::ch('é'), false), "é".as_bytes());
        assert_eq!(key_bytes(k("enter"), false), b"\r");
        assert_eq!(key_bytes(k("esc"), false), b"\x1b");
        assert_eq!(key_bytes(k("backspace"), false), b"\x7f");
        assert_eq!(key_bytes(k("tab"), false), b"\t");
        assert_eq!(key_bytes(k("backtab"), false), b"\x1b[Z");
        assert_eq!(key_bytes(k("ctrl-c"), false), [3]);
        assert_eq!(key_bytes(k("ctrl-d"), false), [4]);
        assert_eq!(key_bytes(k("ctrl-["), false), [0x1b]);
        assert_eq!(key_bytes(k("alt-b"), false), b"\x1bb");
        assert_eq!(key_bytes(k("up"), false), b"\x1b[A");
        assert_eq!(key_bytes(k("up"), true), b"\x1bOA");
        assert_eq!(key_bytes(k("left"), true), b"\x1bOD");
        assert!(key_bytes(k("cmd-v"), false).is_empty(), "⌘ is PORTAL's");
        assert!(key_bytes(k("ctrl-ä"), false).is_empty());
    }

    #[test]
    fn the_ssh_command_passes_the_host_untouched() {
        let c = command("arcade", 100, 30).unwrap();
        assert_eq!(c.program, "ssh");
        assert_eq!(c.args[0], "-tt");
        assert!(c.args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
        let i = c.args.iter().position(|a| a == "--").expect("a --");
        assert_eq!(c.args[i + 1], "arcade");
        assert!(c.args[i + 2].starts_with("stty cols 100 rows 30"));
        assert_eq!(c.args.len(), i + 3, "nothing after the command");
        // no key, user or port is chosen here: the owner's ssh config does it
        assert!(!c.args.iter().any(|a| a == "-i" || a == "-l" || a == "-p"));
    }

    #[test]
    fn a_bad_host_is_refused_by_command() {
        for h in ["", "-oProxyCommand=x", "a b", "a\nb", "-"] {
            assert!(command(h, 80, 24).is_err(), "{h:?}");
        }
        assert!(command("user@arcade.example", 80, 24).is_ok());
    }

    #[test]
    fn an_unterminated_osc_does_not_grow_without_bound() {
        // 10 MB after ESC ] (no terminator): the parser must stay bounded
        // and keep working afterwards.
        let mut p =
            vt100::Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(20).unwrap(), 0);
        p.process(b"\x1b]0;");
        let chunk = vec![b'A'; 1 << 20];
        for _ in 0..10 {
            p.process(&chunk);
        }
        p.process(b"\x07\x1b[2J\x1b[Hok");
        let l = lines_of(p.screen());
        let text: String = l[0].iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, "ok");
    }

    #[test]
    fn stderr_text_is_buffered_across_chunks() {
        // "é" is 0xC3 0xA9: split across two reads it must come out as one
        let mut d = Utf8Stream::default();
        assert_eq!(d.push(b"caf\xC3"), "caf");
        assert_eq!(d.push(b"\xA9\nx"), "é\r\nx");
        // a byte that can never be valid becomes U+FFFD, and the stream goes on
        assert_eq!(d.push(b"\xFFz"), "\u{FFFD}z");
    }

    #[test]
    fn the_screen_becomes_themed_lines() {
        let mut p =
            vt100::Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(20).unwrap(), 0);
        p.process(b"plain \x1b[31mred\x1b[0m \x1b[1;33mwarn\x1b[0m\r\n\x1b[7minv\x1b[0m");
        let l = lines_of(p.screen());
        assert_eq!(l.len(), 3);
        let text: String = l[0].iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, "plain red warn");
        assert_eq!(l[0][1].role, Role::Danger);
        assert_eq!((l[0][3].role, l[0][3].bold), (Role::Warn, true));
        assert_eq!((l[1][0].role, l[1][0].bold), (Role::Accent, true));
        assert!(l[2].is_empty(), "blank rows have no spans");
    }
}
