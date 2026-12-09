//! `flynnosd grants …`: the owner's side of remote MCP access
//! (docs/design/remote-mcp.md §5, §6). Runs on ARCADE as the service's user,
//! against `<data dir>/auth/` (the same store GRID's remote endpoints use,
//! under the same lock), so it works whether the service is running or not.

use crate::cli::Grants;
use crate::commands::Ctx;
use crate::store::AUTH_DIR;
use flynnos_auth::state::State;
use flynnos_auth::{AuthDir, OsRng, ScopeSet, engine, pin};
use flynnos_platform::HomeZone;
use std::io::{BufRead, IsTerminal, Write};

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Where the commands read answers and write output; a test passes buffers.
pub struct Io<'a> {
    pub input: &'a mut dyn BufRead,
    pub out: &'a mut dyn Write,
    /// Input is a terminal: hide what is typed for the PIN.
    pub tty: bool,
}

pub fn run(ctx: &Ctx, g: &Grants) -> Result<u8, String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    let mut input = stdin.lock();
    let mut out = std::io::stdout();
    run_with(
        ctx,
        g,
        &mut Io {
            input: &mut input,
            out: &mut out,
            tty,
        },
        now_ms(),
    )
}

fn auth_dir(ctx: &Ctx) -> Result<AuthDir, String> {
    if !ctx.dirs.data.is_dir() {
        return Err(format!(
            "no data dir at {} (config used: {}; is this the service's user and config?)",
            ctx.dirs.data.display(),
            ctx.config_file.display()
        ));
    }
    AuthDir::open(ctx.dirs.data.join(AUTH_DIR)).map_err(|e| e.to_string())
}

fn read_line(io: &mut Io<'_>) -> Result<String, String> {
    let mut s = String::new();
    io.input.read_line(&mut s).map_err(|e| e.to_string())?;
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

/// On a terminal, read one line with echo off. A small `sh` does the
/// terminal work so that echo comes back on every way out (end, error,
/// Ctrl-C, kill) through its trap; if echo cannot be turned off, refuse
/// rather than show the PIN.
fn read_hidden() -> Result<String, String> {
    use std::process::{Command, Stdio};
    let out = Command::new("sh")
        .arg("-c")
        .arg("trap 'stty echo' EXIT HUP INT TERM; stty -echo || exit 3; IFS= read -r p || exit 4; printf '%s' \"$p\"")
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped())
        .output()
        .map_err(|e| format!("cannot read the PIN: {e}"))?;
    match out.status.code() {
        Some(0) => String::from_utf8(out.stdout).map_err(|_| "the PIN is not UTF-8".to_string()),
        Some(3) => Err("cannot turn off echo on this terminal; refusing to read the PIN".into()),
        _ => Err("no PIN was read".into()),
    }
}

/// Read a secret line; on a terminal, typing is not echoed.
pub(crate) fn read_secret(io: &mut Io<'_>, prompt: &str) -> Result<String, String> {
    let _ = write!(io.out, "{prompt}");
    let _ = io.out.flush();
    if io.tty {
        let r = read_hidden();
        let _ = writeln!(io.out);
        return r;
    }
    read_line(io)
}

/// Overwrite a secret's bytes before it is dropped (best effort).
pub(crate) fn wipe(s: String) {
    let mut b = s.into_bytes();
    b.fill(0);
    std::hint::black_box(&b);
}

/// A string from a request (source, client id, redirect, label) as safe
/// terminal text: control characters escaped, at most 200 characters.
fn shown(s: &str) -> String {
    let mut o: String = s
        .chars()
        .take(200)
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect();
    if s.chars().count() > 200 {
        o.push('…');
    }
    o
}

fn when(zone: &HomeZone, ms: i64) -> String {
    if ms == i64::MAX {
        "never".into()
    } else {
        zone.format(ms)
    }
}

pub fn run_with(ctx: &Ctx, g: &Grants, io: &mut Io<'_>, now: i64) -> Result<u8, String> {
    let dir = auth_dir(ctx)?;
    let zone = &ctx.config.time_zone;
    let err = |e: flynnos_auth::store::StoreError| e.to_string();
    let w = |io: &mut Io<'_>, s: String| {
        let _ = writeln!(io.out, "{s}");
    };
    match g {
        Grants::SetPin => {
            let a = read_secret(io, "new owner PIN: ")?;
            let warning = match pin::policy(&a) {
                Ok(x) => x,
                Err(e) => {
                    wipe(a);
                    return Err(e);
                }
            };
            let b = read_secret(io, "the same PIN again: ")?;
            let same = a == b;
            wipe(b);
            if !same {
                wipe(a);
                return Err("the two PINs differ; nothing changed".into());
            }
            if let Some(m) = warning {
                w(io, format!("note: {m}"));
            }
            let h = pin::hash(&a, &OsRng, pin::DEFAULT_COST);
            wipe(a);
            let h = h?;
            dir.set_pin(&h, |s| {
                s.pin_lock = Default::default();
                s.sources.clear();
            })
            .map_err(err)?;
            w(
                io,
                "PIN set. Live grants are unchanged; the PIN lock is cleared.".into(),
            );
            Ok(0)
        }
        Grants::Unlock => {
            dir.update(|s| {
                s.pin_lock = Default::default();
                s.sources.clear();
            })
            .map_err(err)?;
            w(io, "PIN and blocked sources unlocked.".into());
            Ok(0)
        }
        Grants::List => {
            let st = dir.read().map_err(err)?;
            list(io, ctx, &st, now);
            Ok(0)
        }
        Grants::Pending => {
            let st = dir.read().map_err(err)?;
            let live: Vec<_> = st.consents.iter().filter(|c| c.expires > now).collect();
            if live.is_empty() {
                w(io, "no consent pages are waiting".into());
            }
            for c in live {
                w(
                    io,
                    format!(
                        "{}  opened {}  from {}  client {}  asks {}{}",
                        shown(&c.display),
                        zone.format(c.created),
                        shown(&c.source),
                        shown(&client_name(ctx, &c.client_id)),
                        c.requested,
                        if c.local_approval.is_some() {
                            "  (approved here)"
                        } else {
                            ""
                        }
                    ),
                );
            }
            Ok(0)
        }
        Grants::Approve {
            display,
            scopes,
            label,
        } => {
            let remote = ctx
                .config
                .remote
                .as_ref()
                .ok_or("the config has no [remote] section")?;
            let engine = remote.engine()?;
            let scopes = scopes.as_deref().map(ScopeSet::parse).transpose()?;
            let st = dir.read().map_err(err)?;
            let want = display.trim().to_ascii_uppercase();
            let c = st
                .consents
                .iter()
                .find(|c| c.display == want && c.expires > now)
                .ok_or_else(|| {
                    format!("no waiting request {want} (they expire after 5 minutes)")
                })?;
            w(
                io,
                format!(
                    "request {}: opened {} from {}\n  client: {} ({})\n  redirect: {}\n  asks: {}",
                    shown(&c.display),
                    zone.format(c.created),
                    shown(&c.source),
                    shown(&client_name(ctx, &c.client_id)),
                    shown(&c.client_id),
                    shown(&c.redirect_uri),
                    c.requested
                ),
            );
            let consent_id = c.id.clone();
            w(io, "Approve only a page you opened yourself just now, whose id matches. Approve? [y/N]".into());
            let a = read_line(io)?;
            if !matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                w(io, "not approved".into());
                return Ok(1);
            }
            let (r, _) = dir
                .update(|s| engine.approve_local_id(s, &consent_id, scopes, label.clone(), now))
                .map_err(err)?;
            let (sc, lb) = r?;
            w(
                io,
                format!(
                    "approved {want} with {sc} as label {lb}; press Continue on that page to finish"
                ),
            );
            Ok(0)
        }
        Grants::Revoke { id } => {
            let (n, _) = dir
                .update(|s| match id {
                    Some(i) => {
                        if engine::revoke_grant(s, i, "revoked by the owner", now) {
                            vec![i.clone()]
                        } else {
                            vec![]
                        }
                    }
                    None => engine::revoke_all(s, "revoked by the owner", now),
                })
                .map_err(err)?;
            match (id, n.len()) {
                (Some(i), 0) => Err(format!(
                    "no live grant {} (see `flynnosd grants list`)",
                    shown(i)
                )),
                _ => {
                    w(io, format!("revoked {} grant(s): {}", n.len(), n.join(" ")));
                    Ok(0)
                }
            }
        }
    }
}

fn client_name(ctx: &Ctx, id: &str) -> String {
    ctx.config
        .remote
        .as_ref()
        .and_then(|r| r.clients.iter().find(|c| c.client_id == id))
        .map(|c| c.name.clone())
        .unwrap_or_else(|| id.to_string())
}

fn list(io: &mut Io<'_>, ctx: &Ctx, st: &State, now: i64) {
    let zone = &ctx.config.time_zone;
    if st.grants.is_empty() {
        let _ = writeln!(io.out, "no grants");
    }
    for g in &st.grants {
        let status = match &g.revoked {
            Some(r) => format!("revoked {} ({})", zone.format(r.at), shown(&r.reason)),
            None if g.refresh.expires <= now || g.ends <= now => "expired".into(),
            None => "live".into(),
        };
        let _ = writeln!(
            io.out,
            "{}  {}  client {}  label {}  agent {}  scopes {}\n    approved {} by {}  last used {}  idle end {}  end {}",
            g.id,
            status,
            shown(&client_name(ctx, &g.client_id)),
            shown(&g.label),
            shown(&g.agent),
            g.scopes,
            zone.format(g.created),
            g.approved_by,
            zone.format(g.last_used),
            when(zone, g.refresh.expires),
            when(zone, g.ends),
        );
    }
    if st.pin_lock.locked {
        let _ = writeln!(
            io.out,
            "the PIN is LOCKED: `flynnosd grants unlock` to open it"
        );
    }
    for s in st.sources.iter().filter(|s| s.blocked) {
        let _ = writeln!(io.out, "source {} is blocked", shown(&s.addr));
    }
}

#[cfg(test)]
mod tests;
