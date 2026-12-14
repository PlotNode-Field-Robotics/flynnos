//! Changes made in Home Assistant (FT-67): the record around each one, as
//! for a command on a device: an intent before it is sent, an outcome after.

use crate::Tron;
use crate::principal::Principal;
use flynnos_items::canon::hash_value;
use flynnos_items::model::DeviceActionRec;
use serde_json::json;

/// The action name of a change.
const CHANGE: &str = "ha.change";
/// The longest text kept of what was sent.
const KEPT: usize = 4_000;

impl<S: disc::Store> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    /// Write that `what` is about to be sent to `device` (`DV-6`); the number
    /// of the record. `Err`: it could not be written, so do not send it.
    pub fn ha_intent(
        &self,
        who: &Principal,
        device: &str,
        what: &str,
        why: &str,
    ) -> Result<u64, String> {
        let args = json!({"command": what.chars().take(KEPT).collect::<String>()});
        self.note_device(
            who,
            DeviceActionRec {
                phase: "intent".into(),
                device: device.into(),
                action: CHANGE.into(),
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
    pub fn ha_outcome(&self, who: &Principal, no: u64, ok: Option<bool>, summary: &str) {
        let Some(mut rec) = self
            .reader
            .read(|v, _| v.device_actions.get(&no).map(|d| d.rec.clone()))
        else {
            return;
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
