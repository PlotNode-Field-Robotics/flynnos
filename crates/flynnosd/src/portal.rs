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
//! alone. The one exception is the owner step-up (FT-466): a plan made on
//! `/api/v1/owner/begin` and applied on `/api/v1/owner/finish` with a fresh
//! passkey check for that exact plan runs as `Principal::web_owner`, which
//! TRON limits to confirming an asset, undoing an agent's change, adding,
//! hiding or showing a top-level ticket category, and forgetting a stored
//! file (FT-1554).
//!
//! "Show me" (stage 7, FT-283): with `[portal] show` on (the default) a
//! thread follows `<data>/show/requests.jsonl` ([`crate::portal_show`]) and
//! puts each allowed show on the stream as a `show` event.

use crate::daemon::Runtime;
use crate::logging;
use crate::portal_blob::StoreBlob;
use crate::portal_changes::StoreChanges;
use crate::portal_decisions::StoreDecisions;
use crate::portal_find::{StoreIndex, refusal_reply};
use crate::portal_home::StoreHome;
use crate::portal_item::StoreItem;
use crate::portal_marks::StoreMarks;
use crate::portal_status::StoreStatus;
use crate::portal_work::StoreWork;
use crate::store::AUTH_DIR;
use disc_store_file::FileStore;
use flynnos_auth::AuthDir;
use flynnos_auth::portal_session::{Principal as WhoPrincipal, Stamp, StepUp};
use flynnos_items::ids::display;
use flynnos_mcp::{Core, Ident};
use flynnos_portal_api::{
    ApiState, BuildInfo, CommandEnvelope, CommandReply, Commands, DenyAll, Hub, Limits, Mode,
    OwnerPlanned, PortalAuth, RevealAsset, StatusCode, reveal_action,
};
use flynnos_tron::Principal;
use flynnos_tron::interim::{ApplyErr, ApplyOk, Done};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The owner's forget-a-file (FT-1554).
pub(crate) mod forget;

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
        // the browser extension ids Flynn registered (F-064.5)
        Ok(a) => Some(Arc::new(a.with_extensions(cfg.extension_ids.clone()))),
        Err(e) => {
            logging::error("portal sign-in off", &[("error", &e)]);
            None
        }
    }
}

/// Runs a signed-in person's envelope through TRON as `flynn` (role human).
///
/// Before TRON sees a plan or an inline apply, the same server-side checks the
/// MCP `plan` makes run here (`Core::check_write_ops`, one function for both
/// doors): a masked placeholder or read mask is not a value, and a proposed
/// procedure's `SKILL.md` and files are read from the blob store and checked.
struct TronCommands<S: disc::Store> {
    core: Arc<Core<S>>,
}

impl<S: disc::Store> TronCommands<S>
where
    S::Error: std::fmt::Debug,
{
    /// The refusal for ops the shared checks turn down, or `None`.
    fn refuse_bad_ops(&self, ops: &Value) -> Option<CommandReply> {
        let bad = self.core.check_write_ops(ops, &Ident::local(None));
        if bad.is_empty() {
            return None;
        }
        let problems: Vec<Value> = bad
            .iter()
            .map(|e| json!({"path": e.argument, "code": e.code, "message": e.message}))
            .collect();
        Some(CommandReply {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            body: json!({
                "error": "invalid_argument",
                "message": format!("{} problem(s); nothing was written", problems.len()),
                "problems": problems,
            }),
        })
    }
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

impl<S: disc::Store + Send + 'static> Commands for TronCommands<S>
where
    S::Error: std::fmt::Debug,
{
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return forbidden();
        };
        self.run_as(
            who.writer_name(),
            &format!("portal:{}", p.session_id()),
            env,
        )
    }

    fn owner_plan(
        &self,
        who: &Stamp,
        passkey: &str,
        env: CommandEnvelope,
    ) -> Result<OwnerPlanned, CommandReply> {
        let me = web_owner(who, passkey).ok_or_else(forbidden)?;
        self.owner_plan_as(&me, env)
    }

    fn owner_action(&self, who: &Stamp, passkey: &str, plan_id: &str) -> Option<String> {
        let me = web_owner(who, passkey)?;
        let n = plan_number(plan_id)?;
        let tron = &self.core.tron;
        tron.step_up_action(&me, n)
            .or_else(|| tron.forget_action(&me, n))
    }

    fn reveal(
        &self,
        who: &Stamp,
        proof: StepUp,
        assets: &[RevealAsset],
        auth_now: i64,
    ) -> CommandReply {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return forbidden();
        };
        let approved = proof.session_id() == p.session_id()
            && proof.fresh(auth_now)
            && proof.action() == reveal_action(p.session_id(), assets);
        if !approved {
            return forbidden();
        }
        self.read_hidden(assets)
    }

    fn forget_read(&self, who: &Stamp, blob: &str) -> CommandReply {
        match who.principal() {
            WhoPrincipal::Portal(_) => self.read_file(blob),
            _ => forbidden(),
        }
    }

    fn unattached_files(&self, who: &Stamp) -> CommandReply {
        match who.principal() {
            WhoPrincipal::Portal(_) => self.read_unattached(),
            _ => forbidden(),
        }
    }

    fn owner_apply(
        &self,
        who: &Stamp,
        proof: StepUp,
        plan_id: &str,
        key: &str,
        auth_now: i64,
    ) -> CommandReply {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return forbidden();
        };
        self.owner_apply_as(
            who.writer_name(),
            p.session_id(),
            &proof,
            plan_id,
            key,
            auth_now,
        )
    }
}

fn forbidden() -> CommandReply {
    CommandReply {
        status: StatusCode::FORBIDDEN,
        body: json!({"error": "not_permitted"}),
    }
}

/// `pl-3` -> 3.
fn plan_number(id: &str) -> Option<u64> {
    id.strip_prefix("pl-").and_then(|n| n.parse::<u64>().ok())
}

/// The owner-on-the-web principal for a Portal session and the passkey it
/// signed in with (FT-466). Never for anything but a Portal session.
fn web_owner(who: &Stamp, passkey: &str) -> Option<Principal> {
    let WhoPrincipal::Portal(p) = who.principal() else {
        return None;
    };
    Some(Principal::web_owner(
        who.writer_name(),
        format!("portal:{}", p.session_id()),
        passkey,
    ))
}

impl<S: disc::Store> TronCommands<S>
where
    S::Error: std::fmt::Debug,
{
    /// The hidden values of each asset at the version named; one that moved
    /// on says `changed` and gives none. Read only, and never logged.
    fn read_hidden(&self, assets: &[RevealAsset]) -> CommandReply {
        let tron = &self.core.tron;
        let schema = tron.reader().schema().clone();
        let rows: Vec<Value> = tron.reader().read(|v, _| {
            assets
                .iter()
                .map(|a| {
                    let it = flynnos_items::plan::parse_id(&*schema, &a.id)
                        .ok()
                        .and_then(|id| v.items.get(&id))
                        .filter(|i| i.kind == flynnos_assets::kinds::ASSET && !i.voided);
                    let Some(it) = it else {
                        return json!({"id": a.id, "changed": true});
                    };
                    if flynnos_items::engine::version_token(it.version) != a.version {
                        return json!({"id": a.id, "changed": true});
                    }
                    let vin = it.fields.get("external_ids").and_then(|e| e.get("vin"));
                    json!({
                        "id": a.id,
                        "version": a.version,
                        "serial": it.fields.get("serial"),
                        "plate": it.fields.get("plate"),
                        "vin": vin,
                    })
                })
                .collect()
        });
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "assets": rows}),
        }
    }

    /// In a list of asset confirms (TRON's one list, FT-2012), take out the
    /// assets that changed since they were shown and name them. Any other
    /// list, one over the cap, or one with a repeated id is left as it is
    /// for TRON to refuse whole.
    fn drop_stale_confirms(&self, list: Vec<Value>) -> (Vec<Value>, Vec<String>) {
        fn named(o: &Value) -> Option<(&str, &str)> {
            let shaped = o["op"] == "confirm"
                && o.as_object().is_some_and(|m| {
                    m.keys()
                        .all(|k| matches!(k.as_str(), "op" | "id" | "expected_version" | "reason"))
                });
            if !shaped {
                return None;
            }
            Some((o["id"].as_str()?, o["expected_version"].as_str()?))
        }
        let max = flynnos_tron::step_up::CONFIRM_BATCH_MAX;
        let ids: std::collections::BTreeSet<&str> =
            list.iter().filter_map(|o| Some(named(o)?.0)).collect();
        // every op a well-shaped confirm of its own id, within the cap
        if !(2..=max).contains(&list.len()) || ids.len() != list.len() {
            return (list, Vec::new());
        }
        let tron = &self.core.tron;
        let schema = tron.reader().schema().clone();
        let stale: Vec<String> = tron.reader().read(|v, _| {
            let asset = |id: &str| {
                flynnos_items::plan::parse_id(&*schema, id)
                    .ok()
                    .and_then(|n| v.items.get(&n))
                    .filter(|it| it.kind == flynnos_assets::kinds::ASSET)
            };
            // only a list of assets alone ever leaves one out; anything else
            // stays whole and is refused whole (a stale rule, a mixed list)
            if !list
                .iter()
                .filter_map(named)
                .all(|(id, _)| asset(id).is_some())
            {
                return Vec::new();
            }
            list.iter()
                .filter_map(named)
                .filter(|(id, version)| {
                    asset(id).is_some_and(|it| {
                        it.voided || flynnos_items::engine::version_token(it.version) != *version
                    })
                })
                .map(|(id, _)| id.to_owned())
                .collect()
        });
        let kept = list
            .into_iter()
            .filter(|o| !stale.iter().any(|id| o["id"] == id.as_str()))
            .collect();
        (kept, stale)
    }

    /// Step-up part 1: plan as the owner on the web (TRON refuses every op
    /// a step-up may not run) and name the action the passkey must approve.
    fn owner_plan_as(
        &self,
        me: &Principal,
        env: CommandEnvelope,
    ) -> Result<OwnerPlanned, CommandReply> {
        if env.mode != Mode::Plan {
            return Err(CommandReply {
                status: StatusCode::BAD_REQUEST,
                body: json!({"error": "invalid_argument", "message": "a step-up starts with a plan"}),
            });
        }
        let mut list = env.ops;
        if list.iter().any(|o| o["op"] == "accept_device") {
            list = self.accept_device_ops(&list)?;
        }
        let (list, dropped) = self.drop_stale_confirms(list);
        if list.is_empty() && !dropped.is_empty() {
            return Err(CommandReply {
                status: StatusCode::CONFLICT,
                body: json!({"error": "conflict", "dropped": dropped,
                    "message": "every asset changed since it was shown; look again"}),
            });
        }
        let ops = self.with_reason(list, env.reason.as_deref());
        if flynnos_tron::interim::forget::is_forget_set(&ops) {
            return self.forget_set_plan_as(me, &ops);
        }
        if flynnos_tron::interim::forget::is_forget(&ops) {
            return self.forget_plan_as(me, &ops);
        }
        if let Some(refusal) = self.refuse_bad_ops(&ops) {
            return Err(refusal);
        }
        let tron = &self.core.tron;
        let out = tron
            .plan(me, &ops, None)
            .map_err(|r| refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r))?;
        let action = tron.step_up_action(me, out.n).ok_or_else(|| CommandReply {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: json!({"error": "internal"}),
        })?;
        let mut reply = plan_reply(&out);
        if !dropped.is_empty()
            && let Some(body) = reply.body.as_object_mut()
        {
            body.insert("dropped".into(), json!(dropped));
        }
        Ok(OwnerPlanned { action, reply })
    }

    /// `[{"op":"accept_device","id":"DV-4","expected_version":"v:2"}]`, with
    /// `replaces` and `replaces_version` for the same device set up again, as
    /// the ops that do it, from the one shared builder the MCP `device` tool
    /// uses (FT-747). Ids are matched exactly, never names, and the versions
    /// are what the person was shown: a record that changed since is a
    /// conflict and nothing is planned. Nothing else may be in the batch.
    fn accept_device_ops(&self, list: &[Value]) -> Result<Vec<Value>, CommandReply> {
        let refuse = |status: StatusCode, code: &str, message: &str| CommandReply {
            status,
            body: json!({"error": code, "message": message}),
        };
        let invalid = |m: &str| refuse(StatusCode::UNPROCESSABLE_ENTITY, "invalid_argument", m);
        let [one] = list else {
            return Err(invalid("accept_device is the only op in its batch"));
        };
        let Some(o) = one.as_object().filter(|m| {
            m.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "op" | "id" | "expected_version" | "replaces" | "replaces_version" | "reason"
                )
            })
        }) else {
            return Err(invalid(
                "accept_device takes an id, its version, and optionally replaces with its version",
            ));
        };
        let text = |k: &str| o.get(k).and_then(Value::as_str);
        let exact = |s: &str| flynnos_tron::device_accept::looks_like_id(s);
        let id = text("id")
            .filter(|i| exact(i))
            .ok_or_else(|| invalid("id is a device id like DV-4"))?;
        let version = text("expected_version")
            .ok_or_else(|| invalid("expected_version is the version the page showed, like v:2"))?;
        let replaces = match (
            text("replaces"),
            text("replaces_version"),
            o.contains_key("replaces"),
        ) {
            (None, None, false) if !o.contains_key("replaces_version") => None,
            (Some(r), Some(rv), _) if exact(r) => Some((r, rv)),
            _ => {
                return Err(invalid(
                    "replaces is a device id like DV-1, with replaces_version",
                ));
            }
        };
        let built = self
            .core
            .tron
            .reader()
            .read(|v, _| flynnos_tron::device_accept::accept_ops(v, id, replaces.map(|r| r.0)));
        let ops = match built {
            Ok((_, ops)) => ops.as_array().cloned().unwrap_or_default(),
            Err((code, message)) => {
                return Err(refuse(
                    if code == "not_found" {
                        StatusCode::NOT_FOUND
                    } else {
                        StatusCode::CONFLICT
                    },
                    code,
                    &message,
                ));
            }
        };
        // the versions the plan would read must be the ones that were shown
        let shown: Vec<&str> = match replaces {
            None => vec![version],
            Some((_, rv)) => vec![rv, version],
        };
        let now: Vec<&str> = ops
            .iter()
            .map(|op| op["expected_version"].as_str().unwrap_or(""))
            .collect();
        if shown != now {
            return Err(refuse(
                StatusCode::CONFLICT,
                "conflict",
                "a device changed since it was shown; look again",
            ));
        }
        Ok(ops)
    }

    /// Step-up part 2: apply plan `plan_id` as the owner on the web, only
    /// with a fresh step-up from this session that approved this plan's
    /// action. The principal carries the passkey's short id, so only a
    /// plan made for that passkey applies (TRON matches the principal).
    /// `auth_now` is the sign-in clock the proof was stamped with; the
    /// write's own time is TRON's.
    fn owner_apply_as(
        &self,
        writer: &str,
        session_id: &str,
        proof: &StepUp,
        plan_id: &str,
        key: &str,
        auth_now: i64,
    ) -> CommandReply {
        let me = Principal::web_owner(writer, format!("portal:{session_id}"), proof.passkey_id());
        let tron = &self.core.tron;
        let Some(n) = plan_number(plan_id) else {
            return forbidden();
        };
        let forget = tron.forget_action(&me, n);
        let held = forget.clone().or_else(|| tron.step_up_action(&me, n));
        let approved = proof.session_id() == session_id
            && proof.fresh(auth_now)
            && held.as_deref() == Some(proof.action());
        if !approved {
            return forbidden();
        }
        if forget.is_some() {
            if tron.forget_is_set(&me, n) {
                return self.forget_set_apply_as(&me, n, key);
            }
            return self.forget_apply_as(&me, n, key);
        }
        // an accept applies only to the records as they were planned: a change
        // to another field in between would not conflict by itself
        let current = tron.step_up_ops(&me, n).is_none_or(|ops| {
            flynnos_tron::step_up::accept_shape(&ops).is_none()
                || tron.reader().read(|v, _| {
                    flynnos_tron::device_accept::versions_current(
                        &**tron.reader().schema(),
                        v,
                        &ops,
                    )
                })
        });
        if !current {
            return CommandReply {
                status: StatusCode::CONFLICT,
                body: json!({"error": "conflict", "message": "a device changed since it was shown; look again"}),
            };
        }
        // judged once more under the lock that applies it: a part attached
        // since the check above is not pinned (FT-1878)
        done(
            tron.apply_step_up(&me, n, key, proof.action()),
            &tron.reader(),
        )
    }

    /// The envelope's `reason` copied onto each op that takes one.
    fn with_reason(&self, mut ops: Vec<Value>, reason: Option<&str>) -> Value {
        if let Some(reason) = reason {
            for op in ops.iter_mut().filter(|o| takes_reason(o)) {
                if let Some(m) = op.as_object_mut() {
                    m.entry("reason").or_insert_with(|| json!(reason));
                }
            }
        }
        Value::Array(ops)
    }

    /// The Portal is never sent an asset's `external_ids`, so the VIN it types
    /// arrives alone, and writing it as sent would drop the ids an import
    /// keeps there (FT-2012). An update of them therefore keeps every key it
    /// does not name. The op's `expected_version` still pins what was read.
    fn keep_other_ids(&self, mut ops: Value) -> Value {
        let tron = &self.core.tron;
        let schema = tron.reader().schema().clone();
        for op in ops.as_array_mut().into_iter().flatten() {
            if op["op"] != "update" || !op["set"]["external_ids"].is_object() {
                continue;
            }
            let Some(n) = op["id"]
                .as_str()
                .and_then(|id| flynnos_items::plan::parse_id(&*schema, id).ok())
            else {
                continue;
            };
            let kept = tron.reader().read(|v, _| {
                v.items
                    .get(&n)
                    .filter(|it| it.kind == flynnos_assets::kinds::ASSET)
                    .and_then(|it| it.fields.get("external_ids")?.as_object().cloned())
            });
            if let (Some(mut all), Some(given)) = (kept, op["set"]["external_ids"].as_object()) {
                all.extend(given.clone());
                op["set"]["external_ids"] = Value::Object(all);
            }
        }
        ops
    }

    /// An asset the person adds is confirmed as it is made (CLU AS-002, Flynn's
    /// decision on FT-2012), unless the op says otherwise or carries an import.
    fn confirm_own_adds(mut ops: Value) -> Value {
        for op in ops.as_array_mut().into_iter().flatten() {
            if op["op"] == "create"
                && op["kind"] == "asset"
                && let Some(fields) = op.get_mut("fields").and_then(Value::as_object_mut)
                && !fields.contains_key("import")
            {
                fields
                    .entry("confirm")
                    .or_insert_with(|| json!("confirmed"));
            }
        }
        ops
    }

    /// The envelope as the signed-in person `writer` on `session`. The name
    /// is `flynn` and the session is the sign-in's own: the same person on
    /// the same session can apply what they planned. The channel is `web`
    /// and the role `human`: the ledger records a person on the Portal,
    /// never an MCP agent, and stamps it with the person's own provenance.
    fn run_as(&self, writer: &str, session: &str, env: CommandEnvelope) -> CommandReply {
        let me = Principal::web_human(writer, session);
        let tron = &self.core.tron;
        let ops = Self::confirm_own_adds(self.with_reason(env.ops, env.reason.as_deref()));
        let ops = self.keep_other_ids(ops);
        let key = env.idempotency_key;
        // a plan id applies a plan that was checked when it was made
        if (env.mode == Mode::Plan || env.plan_id.is_none())
            && let Some(refusal) = self.refuse_bad_ops(&ops)
        {
            return refusal;
        }
        if let Some(i) = crate::portal_said::unbound_yes(&ops) {
            return CommandReply {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                body: json!({"error": "invalid_argument",
                    "message": format!("ops/{i}: a yes says what was shown (hash); look again")}),
            };
        }
        if let Some(i) = tron
            .reader()
            .read(|v, _| crate::portal_said::hidden_yes(v, &ops))
        {
            return CommandReply {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                body: json!({"error": "invalid_argument",
                    "message": format!("ops/{i}: it holds characters you cannot see, so it takes no yes")}),
            };
        }
        match (env.mode, env.plan_id) {
            (Mode::Plan, _) => match tron.plan(&me, &ops, None) {
                Ok(out) => plan_reply(&out),
                Err(r) => refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r),
            },
            (Mode::Apply, Some(id)) => {
                let Some(n) = id.strip_prefix("pl-").and_then(|n| n.parse::<u64>().ok()) else {
                    return CommandReply {
                        status: StatusCode::BAD_REQUEST,
                        body: json!({"error": "invalid_argument", "message": "a plan id looks like pl-3"}),
                    };
                };
                done(tron.apply(&me, n, &key), &tron.reader())
            }
            // clearing notices (FT-2022): seen markers are a settings write,
            // never an item change, and have their own inline path
            (Mode::Apply, None) if flynnos_tron::Tron::<S>::is_seen_batch(&ops) => {
                seen_reply(tron.mark_seen_inline(&me, &ops, &key))
            }
            (Mode::Apply, None) => done(tron.apply_inline(&me, &ops, &key), &tron.reader()),
        }
    }
}

/// The answer to an inline `mark_seen`.
fn seen_reply(
    r: Result<Done<flynnos_tron::settings::SeenOut>, flynnos_items::store::Failure>,
) -> CommandReply {
    let (status, body) = match r {
        Ok(Done::Applied(o)) => (StatusCode::OK, json!({"ok": true, "moved": o.moved})),
        Ok(Done::Replay { .. }) => (StatusCode::OK, json!({"ok": true, "replayed": true})),
        Ok(Done::Reused { .. }) => (
            StatusCode::CONFLICT,
            json!({"error": "idempotency_key_reused", "message": "that key was used for a different request; nothing was written", "problems": []}),
        ),
        Err(f) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"error": f.code, "message": f.message, "problems": f.problems.iter().map(|p| p.to_json()).collect::<Vec<_>>()}),
        ),
    };
    CommandReply { status, body }
}

/// A plan's answer: its id, life, digest, counts, preview and warnings.
fn plan_reply(out: &flynnos_tron::interim::PlanOut) -> CommandReply {
    let pl = &out.planned;
    CommandReply {
        status: StatusCode::OK,
        body: json!({
            "ok": true, "plan_id": format!("pl-{}", out.n),
            "expires_in_s": out.ttl_ms / 1000, "digest": pl.digest,
            "counts": pl.counts, "preview": pl.preview,
            "warnings": pl.warnings.iter().map(|w| w.to_json()).collect::<Vec<_>>(),
        }),
    }
}

/// The ids of the items write `rc` made, in the order they were numbered.
fn created_by(v: &flynnos_items::model::View, rc: u64) -> Vec<String> {
    v.journal.get(&rc).map_or_else(Vec::new, |j| {
        j.touched
            .keys()
            .filter(|id| v.items.get(id).is_some_and(|i| i.created.rc == rc))
            .map(|id| display(*id))
            .collect()
    })
}

fn done<S: disc::Store>(
    r: Result<Done<ApplyOk>, ApplyErr>,
    reader: &flynnos_items::ItemReader<S>,
) -> CommandReply
where
    S::Error: std::fmt::Debug,
{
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
                    // what `undo` takes, inside its window (the Review stack's Undo uses it)
                    "receipt": format!("rc-{}", a.committed.no),
                    "proof": flynnos_items::receipt::WriteReceipt::new(
                        a.committed.first_seq, a.committed.count, &a.committed.head).to_json(),
                }),
            }
        }
        Ok(Done::Replay { rc, .. }) => CommandReply {
            status: StatusCode::OK,
            // `receipt` stays the journal number as a string (Portal undo
            // reads it); `proof` is the chain block of FT-204, the same as
            // the first answer's. `created` names what that first write made,
            // so a page whose answer was lost still finds it (FT-694).
            body: json!({"ok": true, "replayed": true, "receipt": format!("rc-{rc}"),
                "created": reader.read(|v, _| created_by(v, rc)),
                "proof": reader.receipt_for(rc).map_or(Value::Null, |r| r.to_json())}),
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
        Err(ApplyErr::Refused(r)) => refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r),
    }
}

/// The MCP core the Portal's command route borrows its checks from: the same
/// code, the same blob store beside the ledger. When the blob store cannot be
/// opened, a proposed procedure is refused (its files cannot be read), never
/// let through unchecked. (That holds for content never checked before: the
/// check remembers a pass by name and hash for the life of the process.)
fn guard_core(rt: &Runtime) -> Arc<Core<FileStore>> {
    let core = Core::new(
        Arc::clone(&rt.tron),
        flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: rt.config.time_zone.clone(),
        },
    );
    let core = core.with_recall_cache(Arc::clone(&rt.recall));
    let ledger = rt.dirs.data.join(crate::store::STORE_FILE);
    let core = match ledger.parent() {
        Some(d) => match flynnos_mcp::blobs::Uploads::new(
            d.join("blobs"),
            &[],
            Some(d),
            flynnos_mcp::blobs::DEFAULT_QUOTA,
        ) {
            Ok(u) => core.with_uploads(u),
            Err(e) => {
                logging::warn(
                    "portal: no uploads and no proposed procedures, the blob store cannot be opened",
                    &[("reason", &e)],
                );
                core
            }
        },
        None => core,
    };
    Arc::new(core)
}

/// Start the listener and the change watcher, if `[portal]` is configured.
pub fn start(
    rt: &Runtime,
    system: Arc<recognizer::SystemStatus>,
) -> Result<Vec<JoinHandle<()>>, String> {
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
    // the address really bound (port 0 in the config: the system picks one);
    // the same-origin check and the log line name this one
    let bound = listener.local_addr().unwrap_or(cfg.listen);
    let reader = rt.tron.reader();
    let start_seq = reader.head().map_or(0, |(seq, _)| seq);
    let hub = Arc::new(Hub::new(start_seq));
    let stop = tokio_util::sync::CancellationToken::new();
    let build = BuildInfo {
        server: format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        web_dir: cfg.web_dir.clone(),
    };
    let mut state = ApiState::new(
        Arc::new(DenyAll),
        Arc::clone(&hub),
        build.clone(),
        stop.clone(),
    )
    .with_hosts(&cfg.hosts, bound.port())
    .with_time_zone(rt.config.time_zone.name());
    // the Home tiles (stage 3), read from the Home Assistant reader's snapshot
    state = state.with_tiles(Arc::new(crate::ha_read::TileView(Arc::clone(&rt.tiles))));
    // the registry (stage 5): kinds, fields and views as data. A data fault
    // is a log line and no route (501), never a daemon that will not start.
    match crate::portal_registry::StoreRegistry::lenient(&**rt.tron.reader().schema()) {
        Ok((r, skipped)) => {
            if !skipped.is_empty() {
                logging::warn(
                    "portal registry skipped kinds the schema does not have",
                    &[("kinds", &skipped.join(","))],
                );
            }
            state = state.with_registry(Arc::new(r));
        }
        Err(e) => logging::warn("portal registry is off", &[("reason", &e)]),
    }
    // the smart filters of the Views screen (stage 5): named `find` selectors
    // kept as data, same rule as the registry
    match crate::portal_smart::StoreSmart::lenient(rt.tron.reader(), rt.config.time_zone.clone()) {
        Ok((s, skipped)) => {
            if !skipped.is_empty() {
                logging::warn(
                    "portal smart filters skipped ones the schema cannot parse",
                    &[("filters", &skipped.join(","))],
                );
            }
            state = state.with_smart(Arc::new(s));
        }
        Err(e) => logging::warn("portal smart filters are off", &[("reason", &e)]),
    }
    // GitHub status (stage 6), read from PERISCOPE's saved state
    state = state.with_github(Arc::new(crate::portal_github::GithubView::new(
        rt.config.sextant.periscope_state.clone(),
    )));
    // Kora (FT-793): device health, incidents, would-haves, scorecard
    if let Some(k) = &rt.kora {
        state = state.with_kora(Arc::new(crate::kora_svc::PortalKora(Arc::clone(k))));
    }
    // the help pages: compiled in, read only
    state = state.with_gem(Arc::new(crate::portal_gem::GemView));
    // the setup line of a new device (HydraP0id)
    if let Some(reach) = rt.reach.clone() {
        state = state.with_setup(Arc::new(crate::setup::Desk {
            tron: Arc::clone(&rt.tron),
            reach,
            joining: std::sync::Mutex::new(()),
        }));
    }
    // sign-in, when a host names it; otherwise DenyAll stays the gate
    if let Some(auth) = rt.portal_auth.as_ref() {
        let core = guard_core(rt);
        // one search over everything written (FT-2011)
        state = state.with_search(Arc::new(crate::portal_search::PortalSearch(Arc::clone(
            &core,
        ))));
        // the same viewer as the uploads: size variants of pictures (FT-1028)
        let viewer = core.viewer.clone();
        state = state
            .with_auth(Arc::clone(auth))
            .with_commands(Arc::new(TronCommands {
                core: Arc::clone(&core),
            }))
            // files a person uploads (FT-676): the same blob store as MCP
            .with_uploads(Arc::new(crate::portal_upload::StoreUpload::new(core)))
            // the compact item index for the browser (stage 4)
            .with_index(Arc::new(StoreIndex::new(rt.tron.reader())))
            // recent changes and undo by change set (stage 5)
            .with_changes(Arc::new(StoreChanges::new(Arc::clone(&rt.tron))))
            // the status updates, newest first (FT-677)
            .with_status_updates(Arc::new(StoreStatus::new(
                rt.tron.reader(),
                rt.config.time_zone.clone(),
            )))
            // Flynn's devices, read only (FT-745)
            .with_devices(Arc::new(crate::portal_devices::StoreDevices::new(
                Arc::clone(&rt.tron),
                rt.reach.clone(),
            )))
            // Flynn's marks on GEM pages (FT-715)
            .with_marks(Arc::new(StoreMarks::new(rt.tron.reader())))
            // notes, Flynn's and agents' for him (FT-862)
            .with_notes(Arc::new(crate::portal_notes::StoreNotes::new(
                rt.tron.reader(),
            )))
            // the Codex landing: one card per article (FT-1030)
            .with_codex(Arc::new(crate::portal_codex::StoreCodex::new(
                rt.tron.reader(),
            )))
            // the ticket categories with their open counts (FT-685)
            .with_categories(Arc::new(crate::portal_categories::StoreCategories::new(
                rt.tron.reader(),
            )))
            // the work overview (stage 6): one index over the ledger
            .with_work(Arc::new(StoreWork::new(rt.tron.reader())))
            // the "Now" board: the same one `get @now` gives
            .with_now(Arc::new(crate::portal_now::StoreNow::new(
                crate::portal_now::core_for(rt),
            )))
            // the asset list (FT-2012)
            .with_assets(Arc::new(
                crate::portal_assets::StoreAssets::new(rt.tron.reader())
                    .with_zone(rt.config.time_zone.clone()),
            ))
            // checkpoints and open loops per project (stage 6)
            .with_loops(Arc::new(crate::portal_loops::StoreLoops::new(
                rt.tron.reader(),
            )))
            // "Said today": what agents recorded him as saying (FT-1913)
            .with_said(Arc::new(crate::portal_said::StoreSaid::new(
                rt.tron.reader(),
                rt.config.time_zone.clone(),
            )))
            // the decision register, read only (stage 6)
            .with_decisions(Arc::new(StoreDecisions::new(rt.tron.reader())))
            // the item page (stage 5): one item, read only
            .with_items(Arc::new(
                StoreItem::new(rt.tron.reader())
                    .with_code_folder(cfg.code_folder.clone())
                    .with_blob_dir(rt.dirs.data.join("blobs")),
            ))
            // attached files (stage 8): only what the item page may show
            .with_blobs(Arc::new(
                StoreBlob::new(rt.tron.reader(), rt.dirs.data.join("blobs")).with_viewer(viewer),
            ))
            // the Review stack: unconfirmed things for a yes or a no (stage 5)
            .with_review(Arc::new(crate::portal_review::StoreReview::new(
                rt.tron.reader(),
            )))
            // Home: the digest, the caught-up mark and the health strip (stage 3)
            .with_home(Arc::new(StoreHome::new(
                Arc::clone(&rt.tron),
                system,
                rt.up.clone(),
                build,
            )));
    }
    let app = flynnos_portal_api::router(state);
    logging::info(
        "portal api up",
        &[
            ("listen", &bound.to_string()),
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
    // "Show me" (FT-283): show requests from the drop file go out as `show`
    // events. A fault here is a log line and no shows, never a daemon that
    // will not start.
    // the MCP side reads the `off` marker: with show off, `get show:true` is a
    // no-op with a note (it never has to read the config)
    crate::portal_show::mark_off(&rt.dirs.data, !cfg.show);
    if !cfg.show {
        logging::info("portal show off", &[("reason", "portal.show = false")]);
    } else {
        match crate::portal_show::ShowWatcher::open(&rt.dirs.data, Arc::clone(&hub)) {
            Ok(w) => {
                let shutdown = rt.shutdown.clone();
                match std::thread::Builder::new()
                    .name("portal-show".into())
                    .spawn(move || crate::portal_show::run(w, shutdown))
                {
                    Ok(handle) => handles.push(handle),
                    Err(e) => logging::warn("portal show off", &[("reason", &e.to_string())]),
                }
            }
            Err(e) => logging::warn("portal show off", &[("reason", &e)]),
        }
    }
    // "1 thing needs you" (Portal stage 11, FT-318): when the approval store
    // changes (an agent proposed a power change, or one was decided or
    // lapsed), the stream says `changed("approval", "", head)` and the open
    // Portal fetches its waiting list. No outside push service: the link
    // also goes back to the agent's chat with the proposal. The file's size
    // and modified time are looked at, not its contents (no lock taken).
    if rt.portal_auth.is_some() {
        let hub = Arc::clone(&hub);
        let shutdown = rt.shutdown.clone();
        let file = rt
            .dirs
            .data
            .join(AUTH_DIR)
            .join(flynnos_auth::approval::store::FILE);
        let stamp = move || {
            std::fs::metadata(&file)
                .ok()
                .map(|m| (m.len(), m.modified().ok()))
        };
        let handle = std::thread::Builder::new()
            .name("portal-approvals".into())
            .spawn(move || {
                let mut seen = stamp();
                while !shutdown.sleep(WATCH_EVERY) {
                    let now = stamp();
                    if now != seen {
                        seen = now;
                        hub.publish("approval", "", hub.head());
                    }
                }
            })
            .map_err(|e| format!("cannot start the approvals watcher: {e}"))?;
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

/// The owner step-up through the real runner and TRON (FT-466).
#[cfg(test)]
mod owner_tests;

/// Flynn's marks through the real runner and TRON (FT-715).
#[cfg(test)]
mod marks_tests;

/// Notes through the real runner and TRON (FT-862).
#[cfg(test)]
mod notes_tests;

/// The Codex landing through the real runner and TRON (FT-1030).
#[cfg(test)]
mod codex_tests;

/// The Devices answer over a fake device (FT-745).
#[cfg(test)]
mod devices_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_tron::{Tron, TronConfig};

    struct T {
        cmds: TronCommands<MemStore>,
        dir: std::path::PathBuf,
    }

    impl Drop for T {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn t(tag: &str) -> T {
        let dir = std::env::temp_dir().join(format!("fdportal-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tron = Tron::boot(
            MemStore::new(),
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(ManualClock::new(1_800_000_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let core = Core::new(
            Arc::new(tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        )
        .with_uploads(
            flynnos_mcp::blobs::Uploads::new(
                dir.join("blobs"),
                &[],
                None,
                flynnos_mcp::blobs::DEFAULT_QUOTA,
            )
            .unwrap(),
        );
        T {
            cmds: TronCommands {
                core: Arc::new(core),
            },
            dir,
        }
    }

    /// An agent connection to upload with: writes need an agent identity.
    fn uploader() -> Ident {
        Ident::local(Some(flynnos_items::model::Actor {
            agent: "desk-a".into(),
            session: "desk-a-s1".into(),
        }))
    }

    impl T {
        fn run(&self, mode: &str, ops: Value, key: &str) -> CommandReply {
            let body = json!({"v": 1, "mode": mode, "ops": ops, "idempotency_key": key});
            let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
            self.cmds.run_as("flynn", "portal:s-test-1", env)
        }

        /// Upload text through the MCP tool, the way a client stores a file;
        /// the `blob:sha256:<hex>` it is stored as.
        fn upload(&self, text: &str, name: &str, key: &str) -> String {
            let b64 = flynnos_mcp::blobs::base64_encode(text.as_bytes());
            let args =
                json!({"files": [{"base64": b64, "filename": name}], "idempotency_key": key});
            let r = self
                .cmds
                .core
                .call("upload", args.as_object().cloned(), &uploader());
            let sc = r.structured_content.unwrap();
            sc["data"]["blobs"][0]["blob"]
                .as_str()
                .unwrap_or_else(|| panic!("upload refused: {sc}"))
                .to_owned()
        }

        fn head(&self) -> Option<(u64, String)> {
            self.cmds.core.tron.reader().head()
        }
    }

    /// FT-676: a file sent to the upload route is stored and recorded as the
    /// person, is served only while it is attached to an item, and both the
    /// attach and the detach run through the ordinary command route.
    #[test]
    fn a_person_uploads_attaches_reads_and_removes_a_file() {
        use flynnos_portal_api::{BlobAnswer, BlobSource, UploadSink};
        let t = t("upload");
        let up = crate::portal_upload::StoreUpload::new(Arc::clone(&t.cmds.core));
        let reader = t.cmds.core.tron.reader();
        let src = StoreBlob::new(t.cmds.core.tron.reader(), t.dir.join("blobs"));
        let text = b"# A synthetic chat\n\nhello\n".to_vec();
        let name = up.clean_name("chat\u{200b}.md").unwrap();
        let send = |key: &str| up.store_as("flynn", "portal:s-test-1", &name, text.clone(), key);
        let r = send("key-up-0001");
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.body["filename"], "chat.md");
        assert_eq!(r.body["mime"], "text/plain");
        assert_eq!(r.body["size"], text.len());
        let blob = r.body["blob"].as_str().unwrap().to_owned();
        let hex = blob.strip_prefix("blob:sha256:").unwrap().to_owned();
        // recorded under the person and the sign-in, not an agent
        let by = reader.read(|v, _| v.blobs[&hex].meta.clone());
        assert_eq!(
            (by.agent.as_str(), by.session.as_str()),
            ("flynn", "portal:s-test-1")
        );
        // the same request again records nothing new; its key is not for another file
        let head = t.head();
        assert_eq!(send("key-up-0001").body["replayed"], true);
        let other = up.store_as(
            "flynn",
            "portal:s-test-1",
            "b.md",
            b"other".to_vec(),
            "key-up-0001",
        );
        assert_eq!(other.status, StatusCode::CONFLICT, "{}", other.body);
        assert_eq!(t.head(), head);
        // stored but attached to nothing: the download route has no such file
        assert!(matches!(src.blob(&hex), BlobAnswer::NotFound));
        let made = t.run(
            "apply",
            json!([{"op": "capture", "subject": "a ticket with a file"}]),
            "key-up-0002",
        );
        let id = made.body["created"][0].as_str().unwrap().to_owned();
        // the page plans, then applies
        let two_step = |ops: Value, key: &str| {
            let run = |body: Value| {
                let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
                let r = t.cmds.run_as("flynn", "portal:s-test-1", env);
                assert_eq!(r.status, StatusCode::OK, "{}", r.body);
                r.body
            };
            let p = run(
                json!({"v": 1, "mode": "plan", "ops": ops, "reason": "a file",
                "idempotency_key": format!("{key}-plan")}),
            );
            run(
                json!({"v": 1, "mode": "apply", "plan_id": p["plan_id"], "reason": "a file",
                "idempotency_key": key}),
            );
        };
        two_step(
            json!([{"op": "attach", "id": id, "blob": blob, "filename": "chat.md"}]),
            "key-up-0003",
        );
        let BlobAnswer::Found(f) = src.blob(&hex) else {
            panic!("an attached file is not served")
        };
        assert_eq!((f.filename.as_str(), f.show), ("chat.md", true));
        let link = reader.read(|v, _| {
            v.blob_attachments(&hex)
                .into_iter()
                .find(|l| l.live())
                .map(|l| l.display())
                .unwrap()
        });
        two_step(json!([{"op": "detach", "link": link}]), "key-up-0004");
        assert!(matches!(src.blob(&hex), BlobAnswer::NotFound));
    }

    /// FT-694: a New ticket whose answer was lost is sent again as it was;
    /// the answer names the one ticket the first try made, and only that.
    #[test]
    fn a_create_sent_again_names_the_ticket_it_made_and_makes_no_other() {
        let t = t("again");
        let send = |body: Value| {
            let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
            t.cmds.run_as("flynn", "portal:s-test-1", env)
        };
        let made = t.run(
            "apply",
            json!([{"op": "capture", "subject": "a synthetic blocker"}]),
            "key-ag-0001",
        );
        let b = made.body["created"][0].as_str().unwrap().to_owned();
        let p = send(
            json!({"v": 1, "mode": "plan", "idempotency_key": "key-ag-0002", "ops": [
            {"op": "create", "kind": "task", "as": "$new", "fields": {"subject": "a synthetic lamp"}},
            {"op": "link", "from": b, "type": "blocks", "to": "$new"}]}),
        );
        assert_eq!(p.status, StatusCode::OK, "{}", p.body);
        let apply = |key: &str| {
            send(
                json!({"v": 1, "mode": "apply", "plan_id": p.body["plan_id"], "idempotency_key": key}),
            )
        };
        let first = apply("key-ag-0003");
        assert_eq!(first.body["created"].as_array().unwrap().len(), 1);
        let head = t.head();
        let again = apply("key-ag-0003");
        assert_eq!(again.status, StatusCode::OK, "{}", again.body);
        assert_eq!(again.body["replayed"], true);
        for k in ["created", "receipt", "proof"] {
            assert_eq!(again.body[k], first.body[k], "{k}");
        }
        // under another key the plan is used up
        let r = apply("key-ag-0004");
        assert_eq!(r.status, StatusCode::NOT_FOUND);
        assert_eq!(r.body["error"], "plan_not_found");
        assert_eq!(t.head(), head, "nothing more was written");
    }

    #[test]
    fn an_asset_page_says_whether_flynn_or_an_agent_confirmed_it() {
        use flynnos_portal_api::{ItemAnswer, ItemSource};
        let t = t("who-confirmed");
        let tron = Arc::clone(&t.cmds.core.tron);
        let run = |who: &flynnos_tron::Principal, ops: Value, key: &str| {
            let p = tron.plan(who, &ops, None).unwrap();
            tron.apply(who, p.n, key).unwrap();
        };
        let add = |name: &str| json!([{"op":"create","kind":"asset","fields":{"name":name}}]);
        let adder = flynnos_tron::Principal::mcp("desk-a", "desk-a-s1");
        run(&adder, add("Synthetic saw"), "k-who-1");
        let pages = StoreItem::new(t.cmds.core.tron.reader());
        let said = |id: &str| match pages.item(id) {
            ItemAnswer::Found(v) => v["asset"]["confirmed"].clone(),
            ItemAnswer::NotFound => panic!("{id} has no page"),
        };
        assert_eq!(said("AS-1"), Value::Null);
        run(
            &flynnos_tron::Principal::mcp("desk-b", "desk-b-s1"),
            json!([{"op":"assess","id":"AS-1","confidence":0.95,"reason":"seen on a receipt"},
                   {"op":"confirm","id":"AS-1"}]),
            "k-who-2",
        );
        assert_eq!(said("AS-1"), json!({"you": false, "agent": "desk-b"}));
        run(&adder, add("Synthetic drill"), "k-who-3");
        run(
            &flynnos_tron::Principal::web_owner("flynn", "portal:s-1", "pk-0001"),
            json!([{"op":"confirm","id":"AS-2","expected_version":"v:1"}]),
            "k-who-4",
        );
        assert_eq!(said("AS-2"), json!({"you": true, "agent": null}));
    }

    #[test]
    fn an_asset_relates_to_an_asset_and_to_a_device_from_its_page() {
        use flynnos_portal_api::{ItemAnswer, ItemSource};
        let t = t("asset-links");
        let pages = StoreItem::new(t.cmds.core.tron.reader());
        let page = |id: &str| match pages.item(id) {
            ItemAnswer::Found(v) => v,
            ItemAnswer::NotFound => panic!("{id} has no page"),
        };
        let n = std::cell::Cell::new(0);
        let send = |mode: &str, rest: Value| {
            n.set(n.get() + 1);
            let mut body = json!({"v": 1, "mode": mode, "reason": "links on the asset page",
                "idempotency_key": format!("key-al-{:04}", n.get())});
            for (k, v) in rest.as_object().unwrap() {
                body[k] = v.clone();
            }
            let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
            t.cmds.run_as("flynn", "portal:s-test-1", env)
        };
        let save = |op: Value| {
            let p = send("plan", json!({"ops": [op]}));
            assert_eq!(p.status, StatusCode::OK, "{op}: {}", p.body);
            let r = send("apply", json!({"plan_id": p.body["plan_id"]}));
            assert_eq!(r.status, StatusCode::OK, "{op}: {}", r.body);
            r.body
        };
        let make = |kind: &str, name: &str| {
            save(json!({"op": "create", "kind": kind, "fields": {"name": name}}))["created"][0]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let truck = make("asset", "Synthetic truck");
        let trailer = make("asset", "Synthetic trailer");
        let tracker = make("device", "synthetic-tracker");

        let ends = page(&truck)["link_choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["ty"] == "relates")
            .map(|c| c["ends"].clone())
            .expect("an asset page offers relates");
        assert_eq!(ends, json!(["FT", "CDX", "AS", "DV"]));

        for far in [&trailer, &tracker] {
            save(json!({"op": "link", "from": truck, "type": "relates", "to": far}));
            let links = page(&truck)["links"].as_array().unwrap().clone();
            assert_eq!(links.len(), 1, "{far}: {links:?}");
            assert_eq!(links[0]["id"], json!(far));
            assert_eq!(links[0]["removable"], true);
            save(json!({"op": "unlink", "link": links[0]["link"]}));
            assert_eq!(page(&truck)["links"], json!([]), "{far}");
        }
    }

    /// FT-690: everything the ticket page offers to link is accepted by the
    /// real rules, goes away again by its record, and the refusals it shows
    /// carry a plain message.
    #[test]
    fn a_person_adds_and_removes_every_offered_link_and_moves_a_ticket() {
        use flynnos_portal_api::{ItemAnswer, ItemSource};
        let t = t("links");
        let made = t.run(
            "apply",
            json!([{"op": "capture", "subject": "a synthetic broken lamp"},
                   {"op": "capture", "subject": "a synthetic new socket"}]),
            "key-ln-0001",
        );
        let a = made.body["created"][0].as_str().unwrap().to_owned();
        let b = made.body["created"][1].as_str().unwrap().to_owned();
        let pages = StoreItem::new(t.cmds.core.tron.reader());
        let page = |id: &str| match pages.item(id) {
            ItemAnswer::Found(v) => v,
            ItemAnswer::NotFound => panic!("{id} has no page"),
        };
        let n = std::cell::Cell::new(0);
        let send = |mode: &str, rest: Value| {
            n.set(n.get() + 1);
            let mut body = json!({"v": 1, "mode": mode, "reason": "links on the ticket page",
                "idempotency_key": format!("key-ln-1{:03}", n.get())});
            for (k, v) in rest.as_object().unwrap() {
                body[k] = v.clone();
            }
            let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
            t.cmds.run_as("flynn", "portal:s-test-1", env)
        };
        let save = |op: Value| {
            let p = send("plan", json!({"ops": [op]}));
            assert_eq!(p.status, StatusCode::OK, "{op}: {}", p.body);
            let r = send("apply", json!({"plan_id": p.body["plan_id"]}));
            assert_eq!(r.status, StatusCode::OK, "{op}: {}", r.body);
            r.body
        };
        let cdx = save(json!({"op": "create", "kind": "article",
            "fields": {"title": "Synthetic lamp notes", "type": "how-to"}}))["created"][0]
            .as_str()
            .unwrap()
            .to_owned();
        let epic = save(json!({"op": "create", "kind": "epic",
            "fields": {"subject": "Synthetic lighting"}}))["created"][0]
            .as_str()
            .unwrap()
            .to_owned();

        let asset = save(json!({"op": "create", "kind": "asset",
            "fields": {"name": "Synthetic lamp post"}}))["created"][0]
            .as_str()
            .unwrap()
            .to_owned();

        let choices = page(&a)["link_choices"].as_array().unwrap().clone();
        assert!(choices.iter().any(|c| c["says"] == "fixed by"));
        // a ticket is linked to an asset from its own page (FT-2012)
        assert!(
            choices
                .iter()
                .any(|c| c["says"] == "is about" && c["ends"] == json!(["AS"]))
        );
        for c in &choices {
            for end in c["ends"].as_array().unwrap() {
                let far = match end.as_str() {
                    Some("CDX") => &cdx,
                    Some("AS") => &asset,
                    _ => &b,
                };
                let (from, to) = if c["dir"] == "in" {
                    (far, &a)
                } else {
                    (&a, far)
                };
                save(json!({"op": "link", "from": from, "type": c["ty"], "to": to}));
                let links = page(&a)["links"].as_array().unwrap().clone();
                assert_eq!(links.len(), 1, "{c}: {links:?}");
                assert_eq!(links[0]["id"], json!(far));
                assert_eq!(links[0]["says"], c["says"]);
                assert_eq!(links[0]["removable"], true);
                save(json!({"op": "unlink", "link": links[0]["link"]}));
                assert_eq!(page(&a)["links"], json!([]), "{c}");
            }
        }

        // a ticket and its blocker in one plan, all or nothing (FT-691): the
        // New ticket form's "Blocked by"
        let both = |blocker: &str| {
            json!({"ops": [
                {"op": "create", "kind": "task", "as": "$new", "fields": {"subject": "a synthetic dimmer"}},
                {"op": "link", "from": blocker, "type": "blocks", "to": "$new"},
            ]})
        };
        let p = send("plan", both(&b));
        assert_eq!(p.status, StatusCode::OK, "{}", p.body);
        let r = send("apply", json!({"plan_id": p.body["plan_id"]}));
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.body["created"].as_array().unwrap().len(), 1);
        let new = r.body["created"][0].as_str().unwrap().to_owned();
        let by = &page(&new)["blocked_by"];
        assert_eq!(by[0]["id"], json!(b));
        assert_eq!(by[0]["title"], "a synthetic new socket");
        assert_eq!(page(&new)["other_blockers"], 0);
        assert_eq!(page(&b)["blocked_by"], json!([]));
        // the blocker closes: free again, though the link stays
        save(json!({"op": "close", "id": b, "expected_version": page(&b)["v"]}));
        assert_eq!(page(&new)["blocked_by"], json!([]));
        assert_eq!(page(&new)["links"].as_array().unwrap().len(), 1);
        // a closed blocker takes no change but a move or a link (FT-1064)
        let r = send(
            "plan",
            json!({"ops": [{"op": "update", "id": b, "expected_version": page(&b)["v"], "set": {"priority": "high"}}]}),
        );
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        let why = r.body["problems"][0]["message"].as_str().unwrap();
        assert!(
            why.starts_with(&format!("{b} is closed and cannot be changed")),
            "{why}"
        );
        save(json!({"op": "reopen", "id": b, "expected_version": page(&b)["v"]}));
        assert_eq!(page(&new)["blocked_by"][0]["id"], json!(b));
        save(json!({"op": "unlink", "link": page(&new)["links"][0]["link"]}));

        // the same link again changes nothing, and the plan says so
        let blocks = |x: &str, y: &str| json!({"op": "link", "from": x, "type": "blocks", "to": y});
        save(blocks(&a, &b));
        let again = send("plan", json!({"ops": [blocks(&a, &b)]}));
        assert_eq!(again.status, StatusCode::OK, "{}", again.body);
        assert_eq!(again.body["preview"][0]["no_change"], true);
        assert_eq!(again.body["warnings"][0]["code"], "no_change");
        // a loop is refused in words
        let r = send("plan", json!({"ops": [blocks(&b, &a)]}));
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        let why = r.body["problems"][0]["message"].as_str().unwrap();
        assert!(why.contains("cycle"), "{why}");

        // the parent: set, then cleared, with the version the page read
        let mv = |parent: Value| json!({"op": "move", "id": a, "expected_version": page(&a)["v"], "parent": parent});
        save(mv(json!(epic)));
        assert_eq!(page(&a)["parent"]["id"], json!(epic));
        save(mv(Value::Null));
        assert_eq!(page(&a)["parent"], Value::Null);

        // `fixes` closes nothing by itself; a closed ticket still takes a
        // link and a move (FT-1064), and a link it has can be taken off
        save(json!({"op": "link", "from": a, "type": "fixes", "to": b}));
        save(json!({"op": "close", "id": a, "expected_version": page(&a)["v"]}));
        assert_eq!(page(&b)["closed"], Value::Null);
        let r = send(
            "plan",
            json!({"ops": [{"op": "link", "from": a, "type": "relates", "to": b}]}),
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let r = send("plan", json!({"ops": [mv(json!(epic))]}));
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let links = page(&a)["links"].as_array().unwrap().clone();
        for l in links {
            save(json!({"op": "unlink", "link": l["link"]}));
        }
        assert_eq!(page(&a)["links"], json!([]));
    }

    #[test]
    fn an_upload_needs_a_name_attach_takes_and_room_in_the_store() {
        use flynnos_portal_api::UploadSink;
        let t = t("upload-no");
        let up = crate::portal_upload::StoreUpload::new(Arc::clone(&t.cmds.core));
        let long = "a".repeat(256);
        for bad in ["", "  ", "..", "a/b.md", "..\\b.md", "\u{202e}", &long] {
            assert!(up.clean_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(up.clean_name(" a\r\nb.md ").unwrap(), "ab.md");
        // the store's quota holds here as it does for the MCP tool
        let small = Core::new(
            Arc::clone(&t.cmds.core.tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        )
        .with_uploads(flynnos_mcp::blobs::Uploads::new(t.dir.join("small"), &[], None, 4).unwrap());
        let up = crate::portal_upload::StoreUpload::new(Arc::new(small));
        let before = t.head();
        let r = up.store_as(
            "flynn",
            "portal:s",
            "a.md",
            b"12345".to_vec(),
            "key-up-0009",
        );
        assert_eq!(r.status, StatusCode::INSUFFICIENT_STORAGE, "{}", r.body);
        assert_eq!(t.head(), before, "nothing was recorded");
    }

    const SKILL: &str = "---\nname: work-ticket\ndescription: Work one Sea ticket from claim to PR.\n---\n# Work a ticket\n\n1. Claim it.\n";

    fn problems(r: &CommandReply) -> Vec<Value> {
        r.body["problems"].as_array().cloned().unwrap_or_default()
    }

    #[test]
    fn a_person_marks_a_notice_seen_without_changing_the_ticket() {
        let t = t("seen");
        let made = t.run(
            "apply",
            json!([{"op": "capture", "subject": "a synthetic notice"}]),
            "key-seen-0001",
        );
        let id = made.body["created"][0].as_str().unwrap().to_owned();
        let r = t.run(
            "apply",
            json!([{"op": "mark_seen", "items": {id: "v:1"}}]),
            "key-seen-0002",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.body["moved"], 1);
    }

    #[test]
    fn a_portal_write_carries_a_receipt_and_a_replay_returns_the_same_one() {
        let t = t("receipt");
        let ops = json!([{"op": "capture", "subject": "a receipt check"}]);
        let first = t.run("apply", ops.clone(), "key-rcpt-0001");
        assert_eq!(first.status, StatusCode::OK, "{}", first.body);
        let rc = &first.body["proof"];
        let (seq, hash) = t.head().unwrap();
        assert_eq!(rc["seq_last"], json!(seq), "{}", first.body);
        assert_eq!(rc["tree_size"], json!(seq + 1));
        assert_eq!(rc["record_hash"], json!(hash));
        assert!(rc["checkpoint"].is_null());
        let again = t.run("apply", ops, "key-rcpt-0001");
        assert_eq!(again.body["replayed"], true, "{}", again.body);
        assert_eq!(again.body["proof"], *rc);
        assert!(first.body["receipt"].as_str().unwrap().starts_with("rc-"));
        assert_eq!(again.body["receipt"], first.body["receipt"]);
    }

    /// The web mock answers a capture and its replay with these keys
    /// (`web/e2e/capture-contract.json`).
    #[test]
    fn capture_answers_carry_the_keys_the_web_mock_is_held_to() {
        let t = t("contract");
        let contract: Value =
            serde_json::from_str(include_str!("../../../web/e2e/capture-contract.json")).unwrap();
        let keys = |r: &CommandReply| {
            let mut k: Vec<String> = r.body.as_object().unwrap().keys().cloned().collect();
            k.sort();
            json!(k)
        };
        let ops = json!([{"op": "capture", "subject": "a synthetic thought"}]);
        let first = t.run("apply", ops.clone(), "key-mock-0001");
        assert_eq!(keys(&first), contract["first_keys"], "{}", first.body);
        let again = t.run("apply", ops, "key-mock-0001");
        assert_eq!(keys(&again), contract["replay_keys"], "{}", again.body);
        assert_eq!(again.body["created"], first.body["created"]);
    }

    #[test]
    fn a_masked_placeholder_is_refused_on_plan_and_inline_apply_and_nothing_is_written() {
        let t = t("mask");
        let before = t.head();
        for (mode, key) in [("plan", "key-mask-0001"), ("apply", "key-mask-0002")] {
            let ops = json!([{"op": "create", "kind": "task",
                "fields": {"subject": "<sensitive>"}}]);
            let r = t.run(mode, ops, key);
            assert_eq!(
                r.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{mode}: {}",
                r.body
            );
            assert_eq!(r.body["error"], "invalid_argument");
            let p = problems(&r);
            assert_eq!(p[0]["path"], "/ops/0/fields/subject", "{mode}: {}", r.body);
            assert!(
                p[0]["message"].as_str().unwrap().contains("placeholder"),
                "{}",
                r.body
            );
        }
        // the read mask in a for_each values list is refused too
        let ops = json!([{"op": "for_each", "values": ["ok", "<sensitive>"],
            "template": {"op": "capture", "subject": "{value}"}}]);
        let r = t.run("plan", ops, "key-mask-0003");
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        assert_eq!(problems(&r)[0]["path"], "/ops/0/values/1");
        assert_eq!(t.head(), before, "nothing was written");
        // a real value passes the check (and the plan is made)
        let r = t.run(
            "plan",
            json!([{"op": "capture", "subject": "a real value"}]),
            "key-mask-0004",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }

    #[test]
    fn a_proposed_procedure_is_checked_before_tron_sees_it() {
        let t = t("skill");
        // a SKILL.md with no front matter
        let bad = t.upload("# no front matter\n", "SKILL.md", "key-sk-0001");
        let ops = json!([{"op": "propose", "name": "work-ticket",
            "files": [{"path": "SKILL.md", "sha256": bad}]}]);
        for (mode, key) in [("plan", "key-sk-0010"), ("apply", "key-sk-0011")] {
            let r = t.run(mode, ops.clone(), key);
            assert_eq!(
                r.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{mode}: {}",
                r.body
            );
            let p = problems(&r);
            assert_eq!(p[0]["path"], "/ops/0/files/0/sha256", "{}", r.body);
            assert!(
                p[0]["message"].as_str().unwrap().contains("SKILL.md"),
                "{}",
                r.body
            );
        }
        // a hidden character in a reference file
        let good = t.upload(SKILL, "SKILL.md", "key-sk-0002");
        let sneaky = t.upload("do \u{2066}this\u{2069}", "notes.md", "key-sk-0003");
        let ops = json!([{"op": "propose", "name": "work-ticket", "files": [
            {"path": "SKILL.md", "sha256": good.clone()},
            {"path": "references/notes.md", "sha256": sneaky}]}]);
        let after_uploads = t.head();
        let r = t.run("plan", ops, "key-sk-0012");
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        let p = problems(&r);
        assert_eq!(p[0]["path"], "/ops/0/files/1/sha256", "{}", r.body);
        assert!(
            p[0]["message"].as_str().unwrap().contains("U+2066"),
            "{}",
            r.body
        );
        assert_eq!(t.head(), after_uploads, "nothing was proposed");
        // a clean proposal is planned and applies
        let plain = t.upload("plain notes", "notes.md", "key-sk-0004");
        let ok = json!([{"op": "propose", "name": "work-ticket", "files": [
            {"path": "SKILL.md", "sha256": good},
            {"path": "references/notes.md", "sha256": plain}]}]);
        let r = t.run("plan", ok, "key-sk-0013");
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }

    #[test]
    fn with_no_blob_store_a_proposal_is_refused_not_waved_through() {
        // The same Core without uploads: the files cannot be read. A refusal
        // holds only for content never checked before: a pass is remembered
        // process-wide by name and hash, so this test uses a name and text no
        // other test uses (tests share the process and run in any order).
        let t0 = t("noblobs");
        let skill = "---\nname: no-blob-skill\ndescription: Used by one test only.\n---\n# Never uploaded elsewhere\n";
        let blob = t0.upload(skill, "SKILL.md", "key-nb-0001");
        let tron = Arc::clone(&t0.cmds.core.tron);
        let core = Core::new(
            tron,
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        );
        let cmds = TronCommands {
            core: Arc::new(core),
        };
        let body = json!({"v": 1, "mode": "plan", "idempotency_key": "key-nb-0002",
            "ops": [{"op": "propose", "name": "no-blob-skill",
                "files": [{"path": "SKILL.md", "sha256": blob}]}]});
        let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
        let r = cmds.run_as("flynn", "portal:s-test-1", env);
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
    }

    #[test]
    fn hidden_values_are_read_only_at_the_version_that_was_shown() {
        let t = t("reveal");
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        t.cmds
            .core
            .tron
            .apply_inline(
                &agent,
                &json!([{"op": "capture", "subject": "agent first"}]),
                "key-rv-0001",
            )
            .unwrap();
        let ops = json!([{"op": "create", "kind": "asset", "fields": {"name": "Synthetic truck",
            "type": "vehicle", "serial": "SYNTH-SERIAL-1", "plate": "SYNTH-PLATE-2",
            "external_ids": {"vin": "SYNTH-VIN-3"}}}]);
        let plan = t.cmds.core.tron.plan(&agent, &ops, None).unwrap();
        t.cmds
            .core
            .tron
            .apply(&agent, plan.n, "key-rv-0002")
            .unwrap();
        let at = |version: &str| RevealAsset {
            id: "AS-1".into(),
            version: version.into(),
        };
        let shown = t.cmds.read_hidden(&[at("v:1")]).body;
        assert_eq!(shown["assets"][0]["serial"], "SYNTH-SERIAL-1", "{shown}");
        assert_eq!(shown["assets"][0]["plate"], "SYNTH-PLATE-2");
        assert_eq!(shown["assets"][0]["vin"], "SYNTH-VIN-3");
        for gone in [
            at("v:2"),
            RevealAsset {
                id: "AS-9".into(),
                version: "v:1".into(),
            },
        ] {
            let r = t.cmds.read_hidden(std::slice::from_ref(&gone)).body;
            assert_eq!(r["assets"][0]["changed"], true, "{r}");
            assert!(!r.to_string().contains("SYNTH-"), "{r}");
        }
    }

    #[test]
    fn an_asset_added_in_the_portal_is_confirmed_and_an_agents_is_not() {
        let t = t("own-add");
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        t.cmds
            .core
            .tron
            .apply_inline(
                &agent,
                &json!([{"op": "capture", "subject": "agent first"}]),
                "key-oa-0001",
            )
            .unwrap();
        let planned = t.run(
            "plan",
            json!([{"op": "create", "kind": "asset", "fields": {"name": "Synthetic drill"}}]),
            "key-oa-0002",
        );
        assert_eq!(planned.status, StatusCode::OK, "{}", planned.body);
        let pid = planned.body["plan_id"].as_str().unwrap().to_owned();
        let body =
            json!({"v": 1, "mode": "apply", "plan_id": pid, "idempotency_key": "key-oa-0002"});
        let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
        let r = t.cmds.run_as("flynn", "portal:s-test-1", env);
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let confirm = t.cmds.core.tron.reader().read(|v, _| {
            v.items
                .values()
                .find(|i| i.kind == "asset")
                .and_then(|i| i.fields.get("confirm").cloned())
        });
        assert_eq!(confirm, Some(json!("confirmed")));
    }

    #[test]
    fn a_portal_write_is_recorded_as_a_person_on_the_web_not_an_mcp_agent() {
        let t = t("prov");
        // a first write by an agent, so the ledger has a record the person's
        // top-label write can rest on
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        t.cmds
            .core
            .tron
            .apply_inline(
                &agent,
                &json!([{"op": "capture", "subject": "agent first"}]),
                "key-pv-0001",
            )
            .unwrap();
        let r = t.run(
            "apply",
            json!([{"op": "capture", "subject": "from the phone"}]),
            "key-pv-0002",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        // the journal says human; the item is flynn's, session portal:...
        let (role, who) = t.cmds.core.tron.reader().read(|v, _| {
            let j = v
                .journal
                .values()
                .rfind(|j| j.blob.str("key").as_deref() == Some("key-pv-0002"))
                .expect("the portal write is journaled");
            (
                j.blob.at("role").as_str().unwrap().to_owned(),
                j.meta.clone(),
            )
        });
        assert_eq!(role, "human");
        assert_eq!(who.agent, "flynn");
        assert_eq!(who.session, "portal:s-test-1");
        // the channel is the web's, never mcp
        let me = Principal::web_human("flynn", "portal:s-test-1");
        assert_eq!(me.channel(), flynnos_tron::Channel::Web);
        assert_ne!(me.channel(), Principal::human("flynn", "x").channel());
    }

    /// What the Review stack's act route sends the runner: plan, then apply
    /// the plan; the reason rides on the plan's envelope.
    fn decide(t: &T, ops: Value, reason: &str, key: &str) -> CommandReply {
        let env = |mode: &str, ops: Option<&Value>, plan: Option<&str>, reason: Option<&str>| {
            let mut b = json!({"v": 1, "mode": mode, "idempotency_key": key});
            if let Some(o) = ops {
                b["ops"] = o.clone();
            }
            if let Some(p) = plan {
                b["plan_id"] = json!(p);
            }
            if let Some(r) = reason {
                b["reason"] = json!(r);
            }
            CommandEnvelope::parse(b.to_string().as_bytes()).unwrap()
        };
        let planned = t.cmds.run_as(
            "flynn",
            "portal:s-test-1",
            env("plan", Some(&ops), None, Some(reason)),
        );
        if planned.status != StatusCode::OK {
            return planned;
        }
        let pid = planned.body["plan_id"].as_str().unwrap().to_owned();
        t.cmds.run_as(
            "flynn",
            "portal:s-test-1",
            env("apply", None, Some(&pid), None),
        )
    }

    fn stack(t: &T) -> Value {
        flynnos_portal_api::ReviewSource::stack(&crate::portal_review::StoreReview::new(
            t.cmds.core.tron.reader(),
        ))
    }

    fn card_of(t: &T, id: &str) -> Option<Value> {
        stack(t)["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == json!(id))
            .cloned()
    }

    /// A connector imports an unconfirmed asset (so an agent may assess
    /// it, AS-011): its id.
    fn import(t: &T, ext: &str, key: &str) -> String {
        let agent = Principal::connector("ha-import", "c1");
        let tron = &t.cmds.core.tron;
        let out = tron
            .plan(
                &agent,
                &json!([{"op": "import_asset", "source": "ha", "external_id": ext,
                         "fields": {"name": "Synthetic pump"}}]),
                None,
            )
            .unwrap_or_else(|r| panic!("{r:?}"));
        match tron.apply(&agent, out.n, key) {
            Ok(Done::Applied(a)) => display(a.committed.created[0].0),
            _ => panic!("import not applied"),
        }
    }

    #[test]
    fn review_decisions_run_as_flynn_on_the_web_with_a_reason_and_can_be_undone() {
        let t = t("review");
        // an unassessed guess: a Portal confirm is refused by AS-002 (never
        // assessed, or below 0.9), and nothing is written
        let a = import(&t, "dev-1", "key-rvw-0001");
        let v = card_of(&t, &a).unwrap()["v"].as_str().unwrap().to_owned();
        let before = t.head();
        let r = decide(
            &t,
            json!([{"op": "confirm", "id": a, "expected_version": v}]),
            "Confirmed in the Review stack (Portal)",
            "key-rvw-0002",
        );
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.body);
        assert_eq!(r.body["error"], "not_permitted", "{}", r.body);
        assert_eq!(t.head(), before, "nothing was written");

        // a reject (ignore) works, and records who, as what, and why
        let r = decide(
            &t,
            json!([{"op": "ignore", "id": a, "expected_version": v}]),
            "a guest's pump, seen once",
            "key-rvw-0003",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let receipt = r.body["receipt"].as_str().unwrap().to_owned();
        let rc: u64 = receipt.strip_prefix("rc-").unwrap().parse().unwrap();
        let (role, who, reasons, confirm) = t.cmds.core.tron.reader().read(|view, _| {
            let j = view.journal.get(&rc).expect("the decision is journaled");
            let it = view.items.values().find(|i| display(i.id) == a).unwrap();
            (
                j.blob.at("role").as_str().unwrap().to_owned(),
                j.meta.clone(),
                flynnos_items::store::reasons_of(&j.blob.parse(), it.id),
                it.fields["confirm"].clone(),
            )
        });
        assert_eq!(role, "human");
        assert_eq!(
            (who.agent.as_str(), who.session.as_str()),
            ("flynn", "portal:s-test-1")
        );
        assert_eq!(reasons, vec!["a guest's pump, seen once".to_string()]);
        assert_eq!(confirm, json!("ignored"));
        assert!(card_of(&t, &a).is_none(), "it left the stack");

        // undo, with the receipt the answer gave: back in the stack
        let r = decide(
            &t,
            json!([{"op": "undo", "receipt": receipt}]),
            "Undone from the Review stack (Portal)",
            "key-rvw-0004",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert!(card_of(&t, &a).is_some(), "it is back in the stack");

        // a stale (older) version is a conflict, nothing written; FT-622: a
        // version the item has not reached is a plain refusal instead
        let before = t.head();
        let r = decide(
            &t,
            json!([{"op": "ignore", "id": a, "expected_version": "v:1"}]),
            "x",
            "key-rvw-0006",
        );
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
        assert_eq!(t.head(), before);

        // an agent assesses it at 0.95: a Portal confirm then works
        let agent = Principal::mcp("desk-a", "desk-a-s1");
        let tron = &t.cmds.core.tron;
        let out = tron
            .plan(
                &agent,
                &json!([{"op": "assess", "id": a, "confidence": 0.95,
                         "reason": "model seen on the box"}]),
                None,
            )
            .unwrap_or_else(|r| panic!("{r:?}"));
        assert!(tron.apply(&agent, out.n, "key-rvw-0007").is_ok());
        let v = card_of(&t, &a).unwrap()["v"].as_str().unwrap().to_owned();
        let r = decide(
            &t,
            json!([{"op": "confirm", "id": a, "expected_version": v}]),
            "Confirmed in the Review stack (Portal)",
            "key-rvw-0008",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert!(card_of(&t, &a).is_none());
    }

    #[test]
    fn an_ask_is_a_comment_by_flynn_that_marks_the_card_and_changes_nothing_else() {
        let t = t("ask");
        let a = import(&t, "dev-1", "key-ask-0001");
        let v = card_of(&t, &a).unwrap()["v"].as_str().unwrap().to_owned();
        let r = t.run(
            "apply",
            json!([{"op": "comment", "id": a,
                    "body": format!("{}Which model is it?", flynnos_portal_api::ASK_PREFIX)}]),
            "key-ask-0002",
        );
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let card = card_of(&t, &a).unwrap();
        assert_eq!(card["asked"], true, "{card}");
        // the asset itself is unchanged: still in the stack, same version
        assert_eq!(card["v"].as_str().unwrap(), v);
    }
}
