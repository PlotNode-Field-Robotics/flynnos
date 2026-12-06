//! Holds on devices: one write runs on a device at a time (devices.md §5.2).
//!
//! A hold has a fence. The fence of a device only goes up: every acquire
//! takes the next number, and the number is written in the device-action
//! record in DISC, so after a restart [`DeviceHolds::seed`] lifts the counter
//! above every fence in the ledger and a fence never repeats. A hold ends
//! when it is released, when its guard drops, or when its time is up (a
//! hung op can't block a device for ever). Releasing with an old fence does
//! nothing.
//!
//! Holds and fences are local to this hub: they order writes made through
//! this FlynnOS and say nothing about anything else that talks to the
//! device (a person at its console, another controller). They are not a lock
//! the device itself enforces.

use crate::plugin::Problem;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The margin added to an op's own timeout to get its hold's life.
pub const HOLD_SLACK_MS: i64 = 60_000;

/// The life of a hold for an op that can take `timeout_ms`: never shorter
/// than the op, so the hold cannot lapse while it runs.
pub fn hold_ttl_ms(timeout_ms: u64) -> i64 {
    (timeout_ms as i64).saturating_add(HOLD_SLACK_MS)
}

/// A hold's life when a caller has no better figure.
pub const HOLD_TTL_MS: i64 = 600_000;

#[derive(Default)]
struct DeviceState {
    /// the highest fence given out
    fence: u64,
    live: Option<(String, i64)>, // holder, expires_ms
}

/// The holds of every device.
#[derive(Default)]
pub struct DeviceHolds {
    s: Mutex<BTreeMap<String, DeviceState>>,
}

/// A hold taken. Dropping it releases it.
pub struct Held<'a> {
    holds: &'a DeviceHolds,
    pub device: String,
    pub fence: u64,
    pub id: String,
}

impl Held<'_> {
    /// Do not release on drop: the op's end is unknown (it timed out and may
    /// still be running), so the device stays held until the hold's own time
    /// is up.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.holds.release(&self.device, self.fence);
    }
}

impl DeviceHolds {
    pub fn new() -> DeviceHolds {
        DeviceHolds::default()
    }

    /// Lift the fence of `device` to at least `fence` (from the ledger at
    /// start). It never lowers it.
    pub fn seed(&self, device: &str, fence: u64) {
        let mut s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        let d = s.entry(device.to_owned()).or_default();
        d.fence = d.fence.max(fence);
    }

    /// Take the hold on `device` for `holder`, or say who has it. A hold of
    /// the same holder is not renewed: one run at a time, even by one agent.
    pub fn acquire(
        &self,
        device: &str,
        holder: &str,
        now_ms: i64,
        ttl_ms: i64,
    ) -> Result<Held<'_>, Problem> {
        let mut s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        let d = s.entry(device.to_owned()).or_default();
        if let Some((h, exp)) = &d.live
            && *exp > now_ms
        {
            return Err(Problem::new(
                "locked",
                format!("another write is running on {device} (held by {h}); nothing was done"),
            )
            .fix("wait for it to finish, then apply again (it expires when the running op's time is up)"));
        }
        d.fence += 1;
        d.live = Some((holder.to_owned(), now_ms + ttl_ms));
        Ok(Held {
            holds: self,
            device: device.to_owned(),
            fence: d.fence,
            id: format!("dh-{device}-{}", d.fence),
        })
    }

    fn release(&self, device: &str, fence: u64) {
        let mut s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = s.get_mut(device)
            && d.fence == fence
        {
            d.live = None;
        }
    }

    /// Who holds `device` now, if anyone.
    pub fn holder(&self, device: &str, now_ms: i64) -> Option<String> {
        let s = self.s.lock().unwrap_or_else(|e| e.into_inner());
        match &s.get(device)?.live {
            Some((h, exp)) if *exp > now_ms => Some(h.clone()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_hold_at_a_time_and_fences_only_rise() {
        let h = DeviceHolds::new();
        let a = h.acquire("d", "claude", 0, HOLD_TTL_MS).unwrap();
        assert_eq!(a.fence, 1);
        let e = h.acquire("d", "claude", 1, HOLD_TTL_MS).err().unwrap();
        assert_eq!(e.code, "locked");
        assert_eq!(h.holder("d", 1).as_deref(), Some("claude"));
        // another device is free
        assert_eq!(h.acquire("e", "x", 1, HOLD_TTL_MS).unwrap().fence, 1);
        drop(a);
        assert!(h.holder("d", 2).is_none());
        assert_eq!(h.acquire("d", "claude", 2, HOLD_TTL_MS).unwrap().fence, 2);
    }

    #[test]
    fn a_hold_expires_and_a_stale_release_does_nothing() {
        let h = DeviceHolds::new();
        let a = h.acquire("d", "one", 0, HOLD_TTL_MS).unwrap();
        let b = h.acquire("d", "two", HOLD_TTL_MS + 1, HOLD_TTL_MS).unwrap();
        assert_eq!(b.fence, 2);
        drop(a); // fence 1 is old: must not free the hold of fence 2
        assert_eq!(h.holder("d", HOLD_TTL_MS + 2).as_deref(), Some("two"));
    }

    #[test]
    fn the_ttl_follows_the_op_and_is_never_shorter_than_it() {
        assert_eq!(hold_ttl_ms(600_000), 660_000);
        let h = DeviceHolds::new();
        let a = h.acquire("d", "x", 0, hold_ttl_ms(600_000)).unwrap();
        // a 10-minute reboot still holds after 10 minutes
        assert_eq!(h.holder("d", 600_001).as_deref(), Some("x"));
        assert!(h.holder("d", 660_001).is_none());
        drop(a);
    }

    #[test]
    fn seeding_lifts_the_fence_above_the_ledger_and_never_lowers_it() {
        let h = DeviceHolds::new();
        h.seed("d", 40);
        h.seed("d", 7);
        assert_eq!(h.acquire("d", "x", 0, HOLD_TTL_MS).unwrap().fence, 41);
    }
}
