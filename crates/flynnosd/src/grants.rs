//! `flynnosd grants …`: the owner's side of remote MCP access
//! (docs/design/remote-mcp.md §5, §6). Runs on ARCADE as the service's user,
//! against `<data dir>/auth/` (the same store GRID's remote endpoints use,
//! under the same lock), so it works whether the service is running or not.

use crate::cli::Grants;
use crate::commands::Ctx;
use crate::store::AUTH_DIR;
use flynnos_auth::state::State;
use flynnos_auth::{AuthDir, OsRng, ScopeSet, pin};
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
            "no data dir at {} (is this the service's user and config?)",
            ctx.dirs.data.display()
        ));
    }
    AuthDir::open(ctx.dirs.data.join(AUTH_DIR)).map_err(|e| e.to_string())
}

fn read_line(io: &mut Io<'_>) -> Result<String, String> {
    let mut s = String::new();
    io.input.read_line(&mut s).map_err(|e| e.to_string())?;
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

/// Read a secret line; on a terminal, typing is not echoed.
fn read_secret(io: &mut Io<'_>, prompt: &str) -> Result<String, String> {
    let _ = write!(io.out, "{prompt}");
    let _ = io.out.flush();
    let stty = |arg: &str| {
        let _ = std::process::Command::new("stty").arg(arg).status();
    };
    if io.tty {
        stty("-echo");
    }
    let r = read_line(io);
    if io.tty {
        stty("echo");
        let _ = writeln!(io.out);
    }
    r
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
            let warning = pin::policy(&a)?;
            let b = read_secret(io, "the same PIN again: ")?;
            if a != b {
                return Err("the two PINs differ; nothing changed".into());
            }
            if let Some(m) = warning {
                w(io, format!("note: {m}"));
            }
            let h = pin::hash(&a, &OsRng, pin::DEFAULT_COST)?;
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
                        c.display,
                        zone.format(c.created),
                        c.source,
                        client_name(ctx, &c.client_id),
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
                    c.display,
                    zone.format(c.created),
                    c.source,
                    client_name(ctx, &c.client_id),
                    c.client_id,
                    c.redirect_uri,
                    c.requested
                ),
            );
            w(io, "Approve only a page you opened yourself just now, whose id matches. Approve? [y/N]".into());
            let a = read_line(io)?;
            if !matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                w(io, "not approved".into());
                return Ok(1);
            }
            let (r, _) = dir
                .update(|s| engine.approve_local(s, display, scopes, label.clone(), now))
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
                .update(|s| {
                    let ids: Vec<String> = s
                        .grants
                        .iter()
                        .filter(|g| g.live() && id.as_ref().is_none_or(|i| &g.id == i))
                        .map(|g| g.id.clone())
                        .collect();
                    for g in &mut s.grants {
                        if ids.contains(&g.id) {
                            g.revoked = Some(flynnos_auth::state::Revoked {
                                at: now,
                                reason: "revoked by the owner".into(),
                            });
                            g.access.clear();
                        }
                    }
                    ids
                })
                .map_err(err)?;
            match (id, n.len()) {
                (Some(i), 0) => Err(format!("no live grant {i} (see `flynnosd grants list`)")),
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
            Some(r) => format!("revoked {} ({})", zone.format(r.at), r.reason),
            None if g.refresh.expires <= now || g.ends <= now => "expired".into(),
            None => "live".into(),
        };
        let _ = writeln!(
            io.out,
            "{}  {}  client {}  label {}  agent {}  scopes {}\n    approved {} by {}  last used {}  idle end {}  end {}",
            g.id,
            status,
            client_name(ctx, &g.client_id),
            g.label,
            g.agent,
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
        let _ = writeln!(io.out, "source {} is blocked", s.addr);
    }
}

#[cfg(test)]
mod tests;
