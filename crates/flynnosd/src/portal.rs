//! The Portal's API listener: `[portal] listen = "127.0.0.1:PORT"`, off when
//! the section is absent. The router, the command envelope and the `/events`
//! stream live in `flynnos-portal-api`; this file starts it and feeds the
//! stream.
//!
//! Sign-in (Portal stage 2): the first name in `[portal] hosts` is the
//! sign-in host (the passkey relying party, `https://<host>`). With a host
//! named, a valid `__Host-session` cookie is the only way past the gate and
//! the `/api/v1/auth` routes are live; without one the gate refuses everyone,
//! so every route except `GET /api/v1/health` and `GET /api/v1/build` answers
//! 401 (RL-57). The first enrol link is minted from the box:
//! `sudo flynnosd owner portal-enrol-link`.
//!
//! A command from a signed-in session runs through TRON as the person `flynn`
//! (role human, never the owner): the writer is made here from the session
//! alone.

use crate::daemon::Runtime;
use crate::logging;
use crate::store::AUTH_DIR;
use disc_store_file::FileStore;
use flynnos_auth::AuthDir;
use flynnos_auth::portal_session::{Principal as WhoPrincipal, Stamp};
use flynnos_items::ids::display;
use flynnos_portal_api::{
    ApiState, BuildInfo, CommandEnvelope, CommandReply, Commands, DenyAll, Hub, Limits, Mode,
    PortalAuth, StatusCode,
};
use flynnos_tron::interim::{ApplyErr, ApplyOk, Done};
use flynnos_tron::{Principal, Tron};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// How often the ledger head is looked at for the change stream.
const WATCH_EVERY: Duration = Duration::from_millis(500);

/// The sign-in service, when `[portal]` names a sign-in host. `None`: no
/// `[portal]`, no host, or the auth dir cannot be opened (logged); the
/// listener then has no way in at all.
pub fn open_auth(config: &crate::config::Config, data: &Path) -> Option<Arc<PortalAuth>> {
    let cfg = config.portal.as_ref()?;
    let Some(host) = cfg.hosts.first() else {
        logging::warn(
            "portal sign-in off",
            &[("why", "[portal] hosts names no sign-in host")],
        );
        return None;
    };
    let dir = match AuthDir::open(data.join(AUTH_DIR)) {
        Ok(d) => d,
        Err(e) => {
            logging::error("portal sign-in off", &[("error", &e.to_string())]);
            return None;
        }
    };
    let audit: flynnos_portal_api::Audit = Arc::new(|event, detail| {
        logging::info("portal auth", &[("event", event), ("detail", detail)]);
    });
    match PortalAuth::for_host(dir, host, audit) {
        Ok(a) => Some(Arc::new(a)),
        Err(e) => {
            logging::error("portal sign-in off", &[("error", &e)]);
            None
        }
    }
}

/// Runs a signed-in person's envelope through TRON as `flynn` (role human).
struct TronCommands {
    tron: Arc<Tron<FileStore>>,
}

/// An op the envelope's `reason` is not copied onto: a capture changes
/// nothing that exists, and a comment is its own record.
fn takes_reason(op: &Value) -> bool {
    !matches!(
        op.get("op").and_then(Value::as_str),
        Some("capture" | "comment" | "mark_seen")
    )
}

fn problem_list(ps: &[flynnos_items::schema::Problem]) -> Vec<Value> {
    ps.iter().map(|p| p.to_json()).collect()
}

impl Commands for TronCommands {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return CommandReply {
                status: StatusCode::FORBIDDEN,
                body: json!({"error": "not_permitted"}),
            };
        };
        // the name is `flynn` and the session is the sign-in's own: the same
        // person on the same session can apply what they planned
        let me = Principal::human(who.writer_name(), format!("portal:{}", p.session_id()));
        let mut ops = env.ops;
        if let Some(reason) = env.reason.as_deref() {
            for op in ops.iter_mut().filter(|o| takes_reason(o)) {
                if let Some(m) = op.as_object_mut() {
                    m.entry("reason").or_insert_with(|| json!(reason));
                }
            }
        }
        let ops = Value::Array(ops);
        let key = env.idempotency_key;
        match (env.mode, env.plan_id) {
            (Mode::Plan, _) => match self.tron.plan(&me, &ops, None) {
                Ok(out) => {
                    let (n, pl) = (out.n, out.planned);
                    CommandReply {
                        status: StatusCode::OK,
                        body: json!({
                            "ok": true, "plan_id": format!("pl-{n}"),
                            "expires_in_s": out.ttl_ms / 1000, "digest": pl.digest,
                            "counts": pl.counts, "preview": pl.preview,
                            "warnings": pl.warnings.iter().map(|w| w.to_json()).collect::<Vec<_>>(),
                        }),
                    }
                }
                Err(r) => CommandReply {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    body: json!({
                        "error": r.lead.or_else(|| r.problems.first().map(|p| p.code)).unwrap_or("invalid_argument"),
                        "message": format!("{} problem(s); nothing was written", r.problems.len()),
                        "problems": problem_list(&r.problems),
                    }),
                },
            },
            (Mode::Apply, Some(id)) => {
                let Some(n) = id.strip_prefix("pl-").and_then(|n| n.parse::<u64>().ok()) else {
                    return CommandReply {
                        status: StatusCode::BAD_REQUEST,
                        body: json!({"error": "invalid_argument", "message": "a plan id looks like pl-3"}),
                    };
                };
                done(self.tron.apply(&me, n, &key))
            }
            (Mode::Apply, None) => done(self.tron.apply_inline(&me, &ops, &key)),
        }
    }
}

fn done(r: Result<Done<ApplyOk>, ApplyErr>) -> CommandReply {
    let refused = |status: StatusCode, code: &str, message: String, ps: Vec<Value>| CommandReply {
        status,
        body: json!({"error": code, "message": message, "problems": ps}),
    };
    match r {
        Ok(Done::Applied(a)) => {
            let created: Vec<String> = a
                .committed
                .created
                .iter()
                .map(|(id, _)| display(*id))
                .collect();
            CommandReply {
                status: StatusCode::OK,
                body: json!({
                    "ok": true, "applied": a.ops, "created": created, "warnings": a.warnings,
                }),
            }
        }
        Ok(Done::Replay { rc, .. }) => CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "replayed": true, "receipt": format!("rc-{rc}")}),
        },
        Ok(Done::Reused { .. }) => refused(
            StatusCode::CONFLICT,
            "idempotency_key_reused",
            "that key was used for a different request; nothing was written".into(),
            vec![],
        ),
        Err(ApplyErr::NotFound) => refused(
            StatusCode::NOT_FOUND,
            "plan_not_found",
            "the plan was lost, or is not yours; plan again".into(),
            vec![],
        ),
        Err(ApplyErr::Expired) => refused(
            StatusCode::GONE,
            "plan_expired",
            "the plan expired; plan again".into(),
            vec![],
        ),
        Err(ApplyErr::Failed { failure, .. }) => refused(
            StatusCode::CONFLICT,
            failure.code,
            failure.message,
            problem_list(&failure.problems),
        ),
        Err(ApplyErr::Refused(r)) => refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_argument",
            format!("{} problem(s); nothing was written", r.problems.len()),
            problem_list(&r.problems),
        ),
    }
}

/// Start the listener and the change watcher, if `[portal]` is configured.
pub fn start(rt: &Runtime) -> Result<Vec<JoinHandle<()>>, String> {
    let Some(cfg) = rt.config.portal.as_ref() else {
        return Ok(Vec::new());
    };
    if !cfg.listen.ip().is_loopback() {
        return Err("portal.listen must be a loopback address".into());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("portal")
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the portal runtime: {e}"))?;
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind(cfg.listen))
        .map_err(|e| format!("cannot listen on {}: {e}", cfg.listen))?;
    let reader = rt.tron.reader();
    let start_seq = reader.head().map_or(0, |(seq, _)| seq);
    let hub = Arc::new(Hub::new(start_seq));
    let stop = tokio_util::sync::CancellationToken::new();
    let mut state = ApiState::new(
        Arc::new(DenyAll),
        Arc::clone(&hub),
        BuildInfo {
            server: format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
            web_dir: cfg.web_dir.clone(),
        },
        stop.clone(),
    )
    .with_hosts(&cfg.hosts, cfg.listen.port());
    // sign-in, when a host names it; otherwise DenyAll stays the gate
    if let Some(auth) = rt.portal_auth.as_ref() {
        state = state
            .with_auth(Arc::clone(auth))
            .with_commands(Arc::new(TronCommands {
                tron: Arc::clone(&rt.tron),
            }));
    }
    let app = flynnos_portal_api::router(state);
    logging::info(
        "portal api up",
        &[
            ("listen", &cfg.listen.to_string()),
            (
                "sign_in",
                if rt.portal_auth.is_some() {
                    "on"
                } else {
                    "off"
                },
            ),
        ],
    );

    let mut handles = Vec::new();
    // The change watcher: the stream carries `changed("ledger", "", seq)`
    // whenever the head moves. It knows only that the ledger moved, so the
    // kind is "ledger"; the client refetches what it shows. Per-item kind and
    // id come when the ledger events are decoded here.
    {
        let hub = Arc::clone(&hub);
        let shutdown = rt.shutdown.clone();
        let handle = std::thread::Builder::new()
            .name("portal-watch".into())
            .spawn(move || {
                let mut seen = start_seq;
                while !shutdown.sleep(WATCH_EVERY) {
                    if let Some((seq, _)) = reader.head()
                        && seq > seen
                    {
                        seen = seq;
                        hub.publish("ledger", "", seq);
                    }
                }
            })
            .map_err(|e| format!("cannot start the portal watcher: {e}"))?;
        handles.push(handle);
    }
    let shutdown = rt.shutdown.clone();
    let server = std::thread::Builder::new()
        .name("portal-api".into())
        .spawn(move || {
            let watcher = {
                let stop = stop.clone();
                runtime.spawn_blocking(move || {
                    while !shutdown.sleep(Duration::from_secs(3600)) {}
                    stop.cancel();
                })
            };
            if let Err(e) = runtime.block_on(flynnos_portal_api::serve(
                listener,
                app,
                stop.clone(),
                Limits::default(),
            )) {
                logging::error("portal api stopped", &[("error", &e.to_string())]);
            }
            stop.cancel();
            drop(watcher);
            runtime.shutdown_timeout(Duration::from_secs(2));
        })
        .map_err(|e| format!("cannot start the portal thread: {e}"))?;
    handles.push(server);
    Ok(handles)
}
