//! Changes sent through a device: in Home Assistant (FT-67), and on the
//! computer behind a PiKVM (FT-751). The record around each one is as for a
//! command on a device: an intent before it is sent, an outcome after.

use crate::Tron;
use crate::principal::Principal;
use flynnos_items::canon::hash_value;
use flynnos_items::model::DeviceActionRec;
use serde_json::json;

/// The longest text kept of what was sent.
const KEPT: usize = 4_000;

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// Write that `what` is about to be sent to `device` (`DV-6`) as
    /// `action` (`ha.change`); the number of the record. `Err`: it could not
    /// be written, so do not send it.
    pub fn sent_intent(
        &self,
        who: &Principal,
        device: &str,
        action: &str,
        what: &str,
        why: &str,
    ) -> Result<u64, String> {
        let args = json!({"command": what.chars().take(KEPT).collect::<String>()});
        self.note_device(
            who,
            DeviceActionRec {
                phase: "intent".into(),
                device: device.into(),
                action: action.into(),
                version: 1,
                risk: "R2".into(),
                plan: String::new(),
                args_hash: hash_value(&args),
                args: Some(args),
                why: why.into(),
                hold: String::new(),
                fence: 0,
                intent: None,
                ok: None,
                code: None,
                summary: None,
                snapshot: None,
                snapshot_hash: None,
            },
        )
    }

    /// Write how change `no` ended. `ok` is `None` when nobody knows.
    pub fn sent_outcome(&self, who: &Principal, no: u64, ok: Option<bool>, summary: &str) {
        // an intent that cannot be read back gets no outcome: one written
        // from blanks would be in the ledger for good
        let Some(full) = self
            .reader
            .read_chain(|v, s| v.device_actions.get(&no).map(|d| d.full_rec(s)))
        else {
            return;
        };
        let mut rec = match full {
            Ok(rec) => rec,
            Err(e) => {
                eprintln!("no outcome written for job J-{no}: {e}");
                return;
            }
        };
        rec.phase = "outcome".into();
        rec.args = None;
        rec.intent = Some(no);
        rec.ok = ok;
        rec.code = Some(
            match ok {
                Some(true) => "done",
                Some(false) => "failed",
                None => "unknown",
            }
            .into(),
        );
        rec.summary = Some(summary.chars().take(200).collect());
        // the change was sent: a lost outcome record must not hide its answer
        let _ = self.note_device(who, rec);
    }
}
