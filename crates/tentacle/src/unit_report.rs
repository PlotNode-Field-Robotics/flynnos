//! The unit list the Tentacle tells Kora (FT-1367), in its heartbeat.
//!
//! Kora's own plans keep a restart step only for a unit that exists on the
//! device. She cannot ask, so the Tentacle tells her, in the channel it
//! already has:
//!
//! - **bounded**: at most [`MAX_UNITS`] names of at most [`MAX_UNIT_LEN`]
//!   characters;
//! - **only when changed**: the full list goes out when it differs from the
//!   one sent before, and again every [`REFRESH_MS`] so a lost heartbeat or
//!   a restarted Kora heals; every other heartbeat carries only the list's
//!   digest, which vouches that the list Kora holds is still right;
//! - **scrubbed**: a name must be a plain systemd unit name, and one the
//!   scrubber would change is left out;
//! - **aged**: the list comes from the systemd collector's last poll and is
//!   sent only while that poll is fresh. A device whose poll fails, or that
//!   has no systemd, sends nothing, and Kora's copy ages out.

use std::collections::BTreeSet;

use kora_core::Scrubber;
use kora_core::names::clean_name;
use kora_core::planner::Units;
use kora_core::reality::{MAX_UNITS, UnitReport, unit_name_ok, units_digest};

use crate::collectors::systemd::UnitInventory;

pub use kora_core::reality::MAX_UNIT_LEN;

/// How long the full list may go unsent while nothing changes.
pub const REFRESH_MS: i64 = 30 * 60 * 1000;

/// Makes the report for each heartbeat.
pub struct UnitReporter {
    inventory: UnitInventory,
    scrubber: Scrubber,
    /// The raw list the clean one below was made from.
    raw: BTreeSet<String>,
    clean: BTreeSet<String>,
    digest: String,
    sent_digest: Option<String>,
    sent_full_ms: i64,
}

impl UnitReporter {
    /// A reporter over the collector's inventory.
    pub fn new(inventory: UnitInventory) -> UnitReporter {
        UnitReporter {
            inventory,
            scrubber: Scrubber::default(),
            raw: BTreeSet::new(),
            clean: BTreeSet::new(),
            digest: String::new(),
            sent_digest: None,
            sent_full_ms: 0,
        }
    }

    fn clean_list(&mut self, raw: &BTreeSet<String>) {
        if *raw == self.raw && !self.digest.is_empty() {
            return;
        }
        let mut clean = BTreeSet::new();
        for n in raw {
            if clean.len() >= MAX_UNITS {
                break;
            }
            // and none whose decoded form hides something (FT-1378): Kora
            // would refuse the whole list
            if unit_name_ok(n)
                && self.scrubber.scrub(n).text == *n
                && clean_name(n, |_| String::new()).is_none()
            {
                clean.insert(n.clone());
            }
        }
        self.digest = units_digest(&clean);
        self.clean = clean;
        self.raw = raw.clone();
    }

    /// The report for a heartbeat sent at `now_ms`, or `None` when the
    /// device has no fresh list to tell.
    pub fn report(&mut self, now_ms: i64) -> Option<UnitReport> {
        let Units::Known(raw) = self.inventory.units_at(now_ms) else {
            // nothing fresh: say nothing, and send the full list when it is back
            self.sent_digest = None;
            return None;
        };
        self.clean_list(&raw);
        let changed = self.sent_digest.as_deref() != Some(self.digest.as_str());
        let due = now_ms.saturating_sub(self.sent_full_ms) >= REFRESH_MS;
        if changed || due {
            self.sent_digest = Some(self.digest.clone());
            self.sent_full_ms = now_ms;
            Some(UnitReport {
                digest: self.digest.clone(),
                names: Some(self.clean.iter().cloned().collect()),
            })
        } else {
            Some(UnitReport {
                digest: self.digest.clone(),
                names: None,
            })
        }
    }
}
