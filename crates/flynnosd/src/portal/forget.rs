//! The server side of the owner's forget-a-file (FT-1554, F-103), for the
//! Portal's button. TRON holds the rules (`flynnos_tron::interim::forget`);
//! this renders the read, plans and applies through the owner step-up, and
//! deletes the bytes once the record is committed.

use super::*;
use flynnos_tron::interim::forget::{Left, Report, older_versions, report, unattached};
use std::time::Duration;

/// The waits before a purge that failed is tried again: an upload may hold
/// the blob store longer than a purge waits for it.
pub(crate) const PURGE_RETRIES: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(300),
];

pub(crate) fn log_purge(why: &str) {
    logging::error("purge incomplete", &[("why", why)]);
}

/// What the confirm must say about pulled-out text.
const HISTORY_NOTE: &str = "Text pulled out of this file into an article stops being shown, but stays in the permanent history.";

/// The most files the list of those on no item sends; `total` counts all.
const MAX_LISTED: usize = 200;

/// The read the button shows. `uses` is what `forget_file` sends back.
fn read_json(hash: &str, r: &Report) -> Value {
    let places: Vec<Value> = r
        .places
        .iter()
        .map(|p| {
            let mut j = json!({"use": p.line, "item": p.item, "kind": p.kind, "live": p.live});
            if let Some(l) = &p.link {
                j["link"] = json!(l);
            }
            if let Some(f) = &p.field {
                j["field"] = json!(f);
            }
            if let Some(c) = &p.comment {
                j["comment"] = json!(c);
            }
            j
        })
        .collect();
    let mut j = json!({
        "blob": format!("blob:sha256:{hash}"),
        "size": r.size,
        "mime": r.mime,
        "names": r.names,
        "uploaded": {"at": r.uploaded_at, "by": r.uploaded_by},
        "uses": r.uses(),
        "places": places,
        "hidden": r.hidden,
        "blockers": r.blockers,
        "text_stays_in_history": r.extracted,
    });
    if let Some(n) = &r.name_note {
        j["name_note"] = json!(n);
    }
    if r.extracted {
        j["note"] = json!(HISTORY_NOTE);
    }
    if let Some(t) = r.forgotten {
        j["forgotten"] = json!({"at": t});
    }
    j
}

fn left_json(left: &[Left]) -> Value {
    left.iter()
        .map(|l| json!({"blob": format!("blob:sha256:{}", l.hash), "why": l.why}))
        .collect()
}

impl<S: disc::Store> TronCommands<S>
where
    S::Error: std::fmt::Debug,
{
    /// `POST /api/v1/owner/file`: one stored file, for a signed-in session.
    pub(super) fn read_file(&self, blob: &str) -> CommandReply {
        let found = blob.strip_prefix("blob:sha256:").and_then(|hash| {
            self.core.tron.reader().read(|v, _| {
                let mut j = read_json(hash, &report(v, hash)?);
                if let Some(ids) = older_versions(v).get(hash) {
                    j["older"] = json!(ids);
                }
                Some(j)
            })
        });
        match found {
            Some(body) => CommandReply {
                status: StatusCode::OK,
                body,
            },
            None => CommandReply {
                status: StatusCode::NOT_FOUND,
                body: json!({"error": "not_found", "message": "no such stored file"}),
            },
        }
    }

    /// `GET /api/v1/owner/files`: the stored files on no item. No bytes.
    pub(super) fn read_unattached(&self) -> CommandReply {
        let u = self
            .core
            .tron
            .reader()
            .read(|v, _| unattached(v, MAX_LISTED));
        let files: Vec<Value> = u
            .files
            .iter()
            .map(|f| {
                json!({
                    "blob": format!("blob:sha256:{}", f.hash),
                    "names": f.names,
                    "name_hidden": f.private,
                    "older": f.older,
                    "never_used": f.never_used,
                    "from": f.from.as_ref().map(|x| json!({"item": x.item, "removed_at": x.removed_at})),
                    "mime": f.mime,
                    "size": f.size,
                    "uploaded": {"at": f.uploaded_at, "by": f.uploaded_by},
                })
            })
            .collect();
        CommandReply {
            status: StatusCode::OK,
            body: json!({"files": files, "total": u.total, "never": u.never, "hidden": u.hidden}),
        }
    }

    pub(super) fn forget_plan_as(
        &self,
        me: &Principal,
        ops: &Value,
    ) -> Result<OwnerPlanned, CommandReply> {
        let out = self
            .core
            .tron
            .forget_plan(me, ops)
            .map_err(|r| refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r))?;
        let hash = ops[0]["blob"]
            .as_str()
            .and_then(|b| b.strip_prefix("blob:sha256:"))
            .unwrap_or_default();
        Ok(OwnerPlanned {
            action: out.action,
            reply: CommandReply {
                status: StatusCode::OK,
                body: json!({
                    "ok": true, "plan_id": format!("pl-{}", out.n),
                    "expires_in_s": out.ttl_ms / 1000,
                    "file": read_json(hash, &out.report),
                }),
            },
        })
    }

    pub(super) fn forget_set_plan_as(
        &self,
        me: &Principal,
        ops: &Value,
    ) -> Result<OwnerPlanned, CommandReply> {
        let out = self
            .core
            .tron
            .forget_set_plan(me, ops)
            .map_err(|r| refusal_reply(StatusCode::UNPROCESSABLE_ENTITY, &r))?;
        Ok(OwnerPlanned {
            action: out.action,
            reply: CommandReply {
                status: StatusCode::OK,
                body: json!({
                    "ok": true, "plan_id": format!("pl-{}", out.n),
                    "expires_in_s": out.ttl_ms / 1000,
                    "count": out.count, "left": left_json(&out.left),
                }),
            },
        })
    }

    /// Commit a set, then delete, as [`Self::forget_apply_as`]. The reply
    /// names what went and what stayed.
    pub(super) fn forget_set_apply_as(&self, me: &Principal, n: u64, key: &str) -> CommandReply {
        let out = self.core.tron.forget_set_apply(me, n, key);
        let (result, forgotten, left) = match out {
            Ok(o) => (Ok(o.done), o.forgotten, o.left),
            Err(e) => (Err(e), Vec::new(), Vec::new()),
        };
        let mut reply = match result.transpose() {
            Some(r) => done(r, &self.core.tron.reader()),
            // nothing could go: nothing was written
            None => CommandReply {
                status: StatusCode::OK,
                body: json!({"ok": true, "applied": 0}),
            },
        };
        if reply.status == StatusCode::OK {
            let gone: Vec<String> = forgotten
                .iter()
                .map(|h| format!("blob:sha256:{h}"))
                .collect();
            reply.body["forgotten"] = json!(gone);
            reply.body["left"] = left_json(&left);
            reply.body["purge_incomplete"] = json!(!self.purge_now());
        }
        reply
    }

    /// Delete the bytes of every forgotten file; false, and tried again in the
    /// background, when something is still there.
    fn purge_now(&self) -> bool {
        let failed = self.core.purge_forgotten();
        for why in &failed {
            logging::error("purge incomplete", &[("why", why)]);
        }
        if !failed.is_empty() {
            self.core.retry_purge(&PURGE_RETRIES, log_purge);
        }
        failed.is_empty()
    }

    /// Commit, then delete. A delete that fails leaves the file forgotten
    /// (no read gives it out), is logged, shows in `verify` and is tried
    /// again in the background, after the next forget and at every start.
    pub(super) fn forget_apply_as(&self, me: &Principal, n: u64, key: &str) -> CommandReply {
        let mut reply = done(
            self.core.tron.forget_apply(me, n, key),
            &self.core.tron.reader(),
        );
        if reply.status == StatusCode::OK {
            reply.body["purge_incomplete"] = json!(!self.purge_now());
        }
        reply
    }
}
