//! Asking for Flynn's physical OK (Portal stage 11, FT-314, FT-318; RL-60).
//!
//! An agent-proposed change to power equipment pauses here: the plan's
//! device ops become one pending approval record in the auth dir
//! (`auth/approvals.json`, `flynnos_auth::approval`), and the agent gets
//! back the Portal link to give Flynn in the chat (the link-mode answer of
//! FT-318; the open Portal also shows "1 thing needs you" through the change
//! stream, see `portal::start`).
//!
//! The plan bytes are made here exactly as TRON makes the text it hashes
//! for a device plan's digest (`flynnos_items::canon::canonical` of
//! `{"device_ops": [...]}`), so the record's plan hash is that digest and
//! the executor can hand the same digest to `ApprovalStore::consume`.
//!
//! Nothing here runs or sends anything to a device: there is no executor in
//! this crate yet. Flynn's own actions never come here (`propose` refuses a
//! Portal principal: FT-319).

use flynnos_auth::AuthDir;
use flynnos_auth::Rng;
use flynnos_auth::approval::{self, ApprovalError, ApprovalStore, ChangeClass, SafetyCase};
use flynnos_auth::portal_session::Principal;
use flynnos_auth::store::StoreError;
use serde_json::{Value, json};

/// What the agent gets back: the record and the page to send Flynn to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalLink {
    pub id: String,
    /// `https://<sign-in host>/approve/<id>`: opens on the iPhone.
    pub url: String,
    /// The plan hash (TRON's digest of the same ops).
    pub plan_hash: String,
    /// An identical live proposal already existed; this is its id.
    pub existing: bool,
    pub expires_ms: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProposeError {
    Approval(ApprovalError),
    Store(String),
}

impl std::fmt::Display for ProposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProposeError::Approval(e) => write!(f, "{e}"),
            ProposeError::Store(e) => write!(f, "the approval store: {e}"),
        }
    }
}

/// The canonical plan text for `device_ops`: what TRON hashes for the plan's
/// digest.
pub fn plan_text(device_ops: &Value) -> String {
    flynnos_items::canon::canonical(&json!({ "device_ops": device_ops }))
}

/// Propose `device_ops` for Flynn's physical OK. `who` is the request's
/// verified principal (an agent; a Portal session is refused), `model` the
/// model the server has on record for that agent's session, `host` the
/// Portal's sign-in host (the first name in `[portal] hosts`).
#[allow(clippy::too_many_arguments)] // one flat call per proposal field
pub fn propose_device_plan(
    dir: &AuthDir,
    who: &Principal,
    model: &str,
    class: ChangeClass,
    device_ops: &Value,
    summary: &str,
    case: &SafetyCase,
    host: &str,
    rng: &dyn Rng,
    now: i64,
) -> Result<ApprovalLink, ProposeError> {
    let text = plan_text(device_ops);
    let hash = approval::plan_hash(text.as_bytes());
    let r = ApprovalStore::new(dir.clone())
        .update(|b| {
            approval::propose(
                b,
                who,
                model,
                class,
                &hash,
                text.as_bytes(),
                summary,
                case,
                rng,
                now,
            )
        })
        .map_err(|e: StoreError| ProposeError::Store(e.to_string()))?
        .map_err(ProposeError::Approval)?;
    Ok(ApprovalLink {
        url: format!("https://{host}/approve/{}", r.id),
        id: r.id,
        plan_hash: hash,
        existing: r.existing,
        expires_ms: r.expires_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_auth::CounterRng;
    use flynnos_auth::approval::ApprovalState;
    use flynnos_auth::portal_session::AgentPrincipal;

    fn tmp() -> std::path::PathBuf {
        // tests start together, and a Mac's clock counts whole microseconds
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "flynnosd-approvals-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn case() -> SafetyCase {
        SafetyCase {
            equipment: "Inverter A".into(),
            setting: "charge current limit".into(),
            old_value: "40 A".into(),
            new_value: "30 A".into(),
            why: "the battery runs warm".into(),
            hazards: "slower charging".into(),
            rollback: "set it back to 40 A".into(),
            citations: vec!["manual p. 12".into()],
        }
    }

    /// The ops in the order an agent might send them (keys unsorted).
    fn ops() -> Value {
        serde_json::from_str(
            r#"[{"op":"device","device":"inverter-a","why":"battery runs warm","action":"set","args":{"to":30,"setting":"charge_current_limit","from":40}}]"#,
        )
        .unwrap()
    }

    #[test]
    fn the_record_holds_trons_digest_and_the_link_points_at_the_page() {
        let p = tmp();
        let dir = AuthDir::open(p.join("auth")).unwrap();
        let agent = Principal::Agent(AgentPrincipal::new("code").unwrap());
        let link = propose_device_plan(
            &dir,
            &agent,
            "test-model-1",
            ChangeClass::PowerEquipment,
            &ops(),
            "Set Inverter A charge current from 40 A to 30 A",
            &case(),
            "portal.example.test",
            &CounterRng::default(),
            1_000,
        )
        .unwrap();
        // the plan hash is exactly TRON's digest of the same ops
        assert_eq!(
            link.plan_hash,
            flynnos_items::canon::hash_value(&json!({"device_ops": ops()}))
        );
        assert_eq!(
            link.url,
            format!("https://portal.example.test/approve/{}", link.id)
        );
        assert!(!link.existing);
        let book = ApprovalStore::new(dir.clone()).read().unwrap();
        let r = book.get(&link.id).unwrap();
        assert_eq!(r.state, ApprovalState::Pending);
        assert_eq!(r.plan, plan_text(&ops()));
        assert_eq!(r.proposed_by.agent, "code");
        // the same proposal again gets the same record back
        let again = propose_device_plan(
            &dir,
            &agent,
            "test-model-1",
            ChangeClass::PowerEquipment,
            &ops(),
            "Set Inverter A charge current from 40 A to 30 A",
            &case(),
            "portal.example.test",
            &CounterRng::default(),
            2_000,
        )
        .unwrap();
        assert_eq!(again.id, link.id);
        assert!(again.existing);
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn ordinary_changes_are_never_proposed() {
        let p = tmp();
        let dir = AuthDir::open(p.join("auth")).unwrap();
        let agent = Principal::Agent(AgentPrincipal::new("code").unwrap());
        let r = propose_device_plan(
            &dir,
            &agent,
            "test-model-1",
            ChangeClass::Ordinary,
            &ops(),
            "s",
            &case(),
            "portal.example.test",
            &CounterRng::default(),
            1_000,
        );
        assert_eq!(r, Err(ProposeError::Approval(ApprovalError::NotGated)));
        assert!(ApprovalStore::new(dir).read().unwrap().records.is_empty());
        let _ = std::fs::remove_dir_all(&p);
    }
}
