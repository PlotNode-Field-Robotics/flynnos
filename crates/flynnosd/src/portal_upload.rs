//! Uploads from the Portal (FT-676): the daemon's half of
//! `POST /api/v1/upload`.
//!
//! [`StoreUpload`] hands the bytes to [`Core::upload_bytes`], the code the MCP
//! `upload` tool runs: one blob store, one quota, one ledger record per new
//! hash. The writer is the signed-in person (role human, channel web), made
//! from the session's stamp, never an agent. Storing attaches nothing: the
//! page sends an `attach` op through the command route next.

use flynnos_auth::portal_session::{Principal as WhoPrincipal, Stamp};
use flynnos_blobs::Error as BlobError;
use flynnos_links::{display_text_ok, filename_ok};
use flynnos_mcp::Core;
use flynnos_mcp::blobs::StoreErr;
use flynnos_portal_api::{CommandReply, StatusCode, UploadSink};
use flynnos_tron::{Done, Principal};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct StoreUpload<S: disc::Store> {
    core: Arc<Core<S>>,
}

fn refused(status: StatusCode, code: &str, message: impl Into<String>) -> CommandReply {
    CommandReply {
        status,
        body: json!({"error": code, "message": message.into()}),
    }
}

impl<S: disc::Store> StoreUpload<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(core: Arc<Core<S>>) -> Self {
        StoreUpload { core }
    }

    /// Store and record `bytes` as the person `writer` on `session`.
    pub(crate) fn store_as(
        &self,
        writer: &str,
        session: &str,
        name: &str,
        bytes: Vec<u8>,
        key: &str,
    ) -> CommandReply {
        let me = Principal::web_human(writer, session);
        let (rec, done) = match self.core.upload_bytes(&me, bytes, key) {
            None => {
                return refused(
                    StatusCode::NOT_IMPLEMENTED,
                    "not_implemented",
                    "this server has no file store",
                );
            }
            Some(Ok(x)) => x,
            Some(Err(e)) => return store_refusal(&e),
        };
        let replayed = match done {
            Ok(Done::Applied(_)) => false,
            Ok(Done::Replay { .. }) => true,
            Ok(Done::Reused { .. }) => {
                return refused(
                    StatusCode::CONFLICT,
                    "idempotency_key_reused",
                    "that key was used for a different file; nothing was recorded",
                );
            }
            Err(f) => return refused(StatusCode::CONFLICT, f.code, f.message),
        };
        let mut body: Value = json!({
            "ok": true,
            "blob": format!("blob:sha256:{}", rec.hash),
            "size": rec.size,
            "mime": rec.mime,
            "filename": name,
        });
        if replayed {
            body["replayed"] = json!(true);
        }
        CommandReply {
            status: StatusCode::OK,
            body,
        }
    }
}

fn store_refusal(e: &StoreErr) -> CommandReply {
    match e {
        StoreErr::Forgotten(m) => refused(StatusCode::CONFLICT, "forgotten", m.clone()),
        StoreErr::Blob(BlobError::FileTooLarge { .. }) => refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the file is too big; nothing was stored",
        ),
        StoreErr::Blob(BlobError::StoreFull { .. }) => refused(
            StatusCode::INSUFFICIENT_STORAGE,
            "store_full",
            "the file store is full; nothing was stored",
        ),
        StoreErr::Blob(BlobError::Locked) => refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "the file store is busy; try again",
        ),
        other => {
            // the reason can name a path on the box: it goes to the log only
            crate::logging::error("portal upload failed", &[("error", &format!("{other:?}"))]);
            refused(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the file could not be stored",
            )
        }
    }
}

impl<S: disc::Store + Send + 'static> UploadSink for StoreUpload<S>
where
    S::Error: std::fmt::Debug,
{
    /// Invisible and control characters are dropped (a phone puts them in
    /// names); what is left must be a name `attach` takes.
    fn clean_name(&self, raw: &str) -> Result<String, String> {
        let shown: String = raw
            .chars()
            .filter(|c| display_text_ok(c.encode_utf8(&mut [0; 4])))
            .collect();
        let name = shown.trim();
        filename_ok(name)?;
        Ok(name.to_owned())
    }

    fn store(&self, who: &Stamp, name: &str, bytes: Vec<u8>, key: &str) -> CommandReply {
        let WhoPrincipal::Portal(p) = who.principal() else {
            return refused(StatusCode::FORBIDDEN, "not_permitted", "sign in first");
        };
        self.store_as(
            who.writer_name(),
            &format!("portal:{}", p.session_id()),
            name,
            bytes,
            key,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::store_path;
    use crate::store::testutil::{forget, tmpdir};
    use disc_store_file::{FileStore, Recovery, SyncPolicy};
    use flynnos_platform::HomeZone;
    use flynnos_tron::{Tron, TronConfig};
    use std::path::Path;

    fn boot(dir: &Path) -> StoreUpload<FileStore> {
        let store =
            FileStore::open(&store_path(dir), SyncPolicy::Always, Recovery::Refuse).unwrap();
        let tron = Tron::boot(
            store,
            flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
            TronConfig::default(),
            Arc::new(flynnos_items::store::ManualClock::new(1_800_000_000_000)),
            Arc::new(flynnos_items::store::CounterRng::default()),
        )
        .unwrap();
        let config = flynnos_mcp::Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        };
        let uploads =
            flynnos_mcp::blobs::Uploads::new(dir.join("blobs"), &[], None, 1 << 30).unwrap();
        StoreUpload::new(Arc::new(
            Core::new(Arc::new(tron), config).with_uploads(uploads),
        ))
    }

    /// FT-1554: the Portal's upload route refuses a forgotten file too.
    #[test]
    fn a_forgotten_file_is_refused_at_the_portal() {
        let dir = tmpdir("pupload-forgot");
        let send = |up: &StoreUpload<FileStore>, key: &str| {
            up.store_as(
                "flynn",
                "portal:s-test-1",
                "a.txt",
                b"synthetic words".to_vec(),
                key,
            )
        };
        let up = boot(&dir);
        let r = send(&up, "key-up-forgot-1");
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let blob = r.body["blob"].as_str().unwrap().to_owned();
        drop(up);
        forget(&dir, blob.strip_prefix("blob:sha256:").unwrap(), 900_001);
        let r = send(&boot(&dir), "key-up-forgot-2");
        assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
        assert_eq!(r.body["error"], "forgotten", "{}", r.body);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
