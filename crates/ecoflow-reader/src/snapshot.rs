//! The latest decoded value of everything the unit has pushed.

use crate::frame::Frame;
use crate::layout::{self, Block, KitEntry, Val};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockId {
    Pd,
    Ems,
    Inv,
    Mppt,
    Kit,
    Pack(u8),
    /// Replies: the DC input current GET (5/32/72), and 5/32/82 if the unit
    /// sends it (the reader never asks for it: vwt12eh8's `get_dc_in_type` is
    /// byte for byte `set_dc_in_type(0)` on a DELTA Pro).
    Reply,
}

/// How long a block may be missing before its values count as unknown. The
/// slowest block the unit pushes comes every 3 s.
pub const BLOCK_FRESH: Duration = Duration::from_secs(15);

/// Pushed blocks held in `flat`, with the prefix of their keys.
const FLAT_BLOCKS: [(BlockId, &str); 4] = [
    (BlockId::Pd, "pd_"),
    (BlockId::Ems, "ems_"),
    (BlockId::Inv, "inv_"),
    (BlockId::Mppt, "mppt_"),
];

#[derive(Clone, Debug, Default)]
pub struct Pack {
    pub map: Block,
    pub cells: Vec<f64>,
    pub temps: Vec<i64>,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    /// Everything except the packs: pd_*, ems_*, inv_*, mppt_*, reply_*, calc_*.
    pub flat: Block,
    pub packs: [Option<Pack>; 3],
    pub kit: Vec<KitEntry>,
    pub product: Option<u16>,
    seen: BTreeMap<BlockId, Instant>,
}

impl Snapshot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take a frame in. Returns the block it updated, if it was one we decode.
    pub fn ingest(&mut self, f: &Frame, now: Instant) -> Option<BlockId> {
        let (src, set, id) = f.key();
        if set == 1 && id == 5 {
            self.product = layout::product_of(&f.payload);
            return None;
        }
        // Until the product is known to be a DELTA Pro nothing else is trusted.
        if self.product != Some(layout::PRODUCT_DELTA_PRO) {
            return None;
        }
        let block = match (src, set, id) {
            (2, 32, 2) => {
                self.merge(layout::PD, &f.payload);
                BlockId::Pd
            }
            (3, 32, 2) => {
                self.merge(layout::EMS, &f.payload);
                BlockId::Ems
            }
            (4, 32, 2) => {
                self.merge(layout::INV, &f.payload);
                BlockId::Inv
            }
            (5, 32, 2) => {
                self.merge(layout::MPPT, &f.payload);
                BlockId::Mppt
            }
            (3 | 6, 32, 50) => {
                let b = layout::decode(layout::BMS, &f.payload);
                let slot = match b.get("bms_num").and_then(Val::as_i64) {
                    Some(n @ 0..=2) => n as u8,
                    _ => return None,
                };
                let (cells, temps) = layout::bms_cells(&f.payload);
                let mut map = b;
                if let (Some(v), Some(a)) = (
                    map.get("bms_vol").and_then(Val::as_f64),
                    map.get("bms_amp").and_then(Val::as_f64),
                ) {
                    map.insert("calc_power".into(), Val::F((v * a * 10.0).round() / 10.0));
                }
                if let (Some(hi), Some(lo)) = (
                    map.get("bms_cell_max_v").and_then(Val::as_f64),
                    map.get("bms_cell_min_v").and_then(Val::as_f64),
                ) {
                    map.insert(
                        "calc_cell_delta_mv".into(),
                        Val::I(((hi - lo) * 1000.0).round() as i64),
                    );
                }
                self.packs[usize::from(slot)] = Some(Pack { map, cells, temps });
                BlockId::Pack(slot)
            }
            (3, 3, 14) => {
                self.kit = layout::decode_kit(&f.payload);
                BlockId::Kit
            }
            (5, 32, 72) if f.payload.len() >= 4 => {
                let ma =
                    u32::from_le_bytes([f.payload[0], f.payload[1], f.payload[2], f.payload[3]]);
                self.flat
                    .insert("reply_dc_in_current_ma".into(), Val::I(i64::from(ma)));
                BlockId::Reply
            }
            (5, 32, 82) if !f.payload.is_empty() => {
                self.flat
                    .insert("reply_dc_in_type".into(), Val::I(i64::from(f.payload[0])));
                BlockId::Reply
            }
            _ => return None,
        };
        self.seen.insert(block, now);
        self.derive();
        Some(block)
    }

    fn merge(&mut self, l: &[layout::Field], payload: &[u8]) {
        for (k, v) in layout::decode(l, payload) {
            self.flat.insert(k, v);
        }
    }

    /// Values computed from several blocks.
    fn derive(&mut self) {
        let soc = self
            .flat
            .get("ems_soc_f32")
            .cloned()
            .or_else(|| self.flat.get("pd_soc").cloned());
        if let Some(s) = soc {
            self.flat.insert("calc_battery_level".into(), s);
        }
        let w: Vec<f64> = self
            .packs
            .iter()
            .flatten()
            .filter_map(|p| p.map.get("calc_power").and_then(Val::as_f64))
            .collect();
        if !w.is_empty() {
            self.flat.insert(
                "calc_battery_power".into(),
                Val::F((w.iter().sum::<f64>() * 10.0).round() / 10.0),
            );
        }
        // Charging: more power in than out, below the charge limit (same idea as
        // the earlier Home Assistant integration for this protocol).
        if let (Some(i), Some(o)) = (self.num("pd_in_w"), self.num("pd_out_w")) {
            let below = match (self.num("calc_battery_level"), self.num("ems_max_soc")) {
                (Some(l), Some(m)) => l < m,
                _ => true,
            };
            self.flat
                .insert("calc_charging".into(), Val::I(i64::from(i > o && below)));
        }
        let problem = ["pd_err", "inv_err", "mppt_fault"]
            .iter()
            .any(|k| self.int(k).is_some_and(|v| v != 0))
            || self.packs.iter().flatten().any(|p| {
                p.map
                    .get("bms_err")
                    .and_then(Val::as_i64)
                    .is_some_and(|v| v != 0)
                    || p.map
                        .get("bms_fault")
                        .and_then(Val::as_i64)
                        .is_some_and(|v| v != 0)
            });
        self.flat
            .insert("calc_problem".into(), Val::I(i64::from(problem)));
        if let Some(v) = self.num("inv_acin_v") {
            self.flat
                .insert("calc_ac_in_present".into(), Val::I(i64::from(v > 50.0)));
        }
    }

    /// A copy for showing: blocks and packs not seen for `within` are left out
    /// and the computed values are worked out again without them. `self` keeps
    /// everything (writes are checked against it).
    pub fn fresh_view(&self, now: Instant, within: Duration) -> Snapshot {
        let stale = |b| self.age(b, now).is_some_and(|a| a > within);
        let mut v = self.clone();
        v.flat.retain(|k, _| {
            !k.starts_with("calc_")
                && !FLAT_BLOCKS
                    .iter()
                    .any(|(b, p)| k.starts_with(p) && stale(*b))
        });
        for (n, p) in (0u8..).zip(v.packs.iter_mut()) {
            if stale(BlockId::Pack(n)) {
                *p = None;
            }
        }
        v.derive();
        // An extra battery can be unplugged; the main one cannot, so without
        // it the bank's power is not known.
        if stale(BlockId::Pack(0)) {
            v.flat.remove("calc_battery_power");
        }
        // The charge limit is in the EMS block.
        if stale(BlockId::Ems) {
            v.flat.remove("calc_charging");
        }
        // "No problem" needs every module that reports errors.
        let blind = [BlockId::Pd, BlockId::Inv, BlockId::Mppt, BlockId::Pack(0)]
            .into_iter()
            .any(stale);
        if blind && v.int("calc_problem") == Some(0) {
            v.flat.remove("calc_problem");
        }
        v
    }

    pub fn num(&self, key: &str) -> Option<f64> {
        self.flat.get(key).and_then(Val::as_f64)
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        self.flat.get(key).and_then(Val::as_i64)
    }

    pub fn seen(&self, b: BlockId) -> Option<Instant> {
        self.seen.get(&b).copied()
    }

    /// Updated at or after `t`.
    pub fn fresh_since(&self, b: BlockId, t: Instant) -> bool {
        self.seen(b).is_some_and(|s| s >= t)
    }

    pub fn age(&self, b: BlockId, now: Instant) -> Option<Duration> {
        self.seen(b).map(|s| now.saturating_duration_since(s))
    }

    /// The four blocks the main device needs before it is announced.
    pub fn ready(&self) -> bool {
        self.product == Some(layout::PRODUCT_DELTA_PRO)
            && [BlockId::Pd, BlockId::Ems, BlockId::Inv, BlockId::Mppt]
                .iter()
                .all(|b| self.seen.contains_key(b))
    }

    /// Is extra battery `n` (1 or 2) present: the pack list says so, or the
    /// EMS connection flags do, or its own frames arrive.
    pub fn extra_present(&self, n: u8, now: Instant) -> bool {
        let fresh = self
            .age(BlockId::Pack(n), now)
            .is_some_and(|a| a < Duration::from_secs(30));
        let kit = self
            .kit
            .get(usize::from(n) - 1)
            .is_some_and(|k| k.available);
        fresh || kit
    }

    pub fn extra_fresh(&self, n: u8, now: Instant, within: Duration) -> bool {
        self.age(BlockId::Pack(n), now).is_some_and(|a| a <= within)
    }
}

#[cfg(test)]
pub mod testutil {
    use crate::frame::{Frame, FrameReader, from_hex};

    /// The scrubbed real frames from `tests/fixtures`, by name.
    pub fn fixtures() -> Vec<(String, Frame)> {
        let text = include_str!("../tests/fixtures/delta_pro_frames.txt");
        text.lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                let (name, hex) = l.split_once(' ').unwrap();
                let mut r = FrameReader::new();
                r.push(&from_hex(hex).unwrap());
                (name.to_string(), r.next_frame().expect(name))
            })
            .collect()
    }

    pub fn loaded() -> crate::snapshot::Snapshot {
        let mut s = crate::snapshot::Snapshot::new();
        let t = std::time::Instant::now();
        for name in [
            "product_info_pd",
            "pd",
            "ems",
            "inv",
            "mppt",
            "bms_main",
            "bms_extra",
            "kit",
        ] {
            s.ingest(&fixture(name), t);
        }
        s
    }

    pub fn fixture(name: &str) -> Frame {
        fixtures().into_iter().find(|(n, _)| n == name).unwrap().1
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn fixtures_all_parse_and_crc() {
        assert_eq!(fixtures().len(), 17);
    }

    #[test]
    fn decodes_the_real_unit() {
        let s = loaded();
        assert!(s.ready());
        assert_eq!(s.int("pd_model"), Some(2));
        assert_eq!(s.int("inv_cfg_ac_en"), Some(1));
        let v = s.num("inv_out_v").unwrap();
        assert!((110.0..130.0).contains(&v), "{v}");
        assert_eq!(s.int("inv_cfg_freq"), Some(2));
        assert_eq!(s.int("inv_slow_w"), Some(800));
        assert_eq!(s.int("ems_max_soc"), Some(100));
        assert_eq!(s.int("mppt_cfg_dc_chg_ma"), Some(8000));
        assert_eq!(s.int("pd_ac_auto"), Some(1));
        assert_eq!(s.int("pd_min_ac_out_soc"), Some(20));
        assert_eq!(s.int("pd_backup_soc"), Some(80));
        assert_eq!(s.int("pd_beep"), Some(0));
        assert_eq!(s.int("pd_e_ac_out"), Some(6_937_226));
        let b0 = s.packs[0].as_ref().unwrap();
        let b1 = s.packs[1].as_ref().unwrap();
        assert_eq!(b0.cells.len(), 15);
        assert_eq!(b1.cells.len(), 15);
        assert_eq!(b1.temps.len(), 4);
        assert_eq!(b0.map["bms_design_mah"], Val::I(80_000));
        assert!(s.packs[2].is_none());
        assert_eq!(s.kit.len(), 2);
        assert!(s.kit[0].available && !s.kit[1].available);
        assert!(s.extra_present(1, Instant::now()));
        assert!(!s.extra_present(2, Instant::now()));
    }

    #[test]
    fn nothing_is_trusted_before_the_product_is_known() {
        let mut s = Snapshot::new();
        assert!(s.ingest(&fixture("pd"), Instant::now()).is_none());
        assert!(!s.ready());
    }

    #[test]
    fn another_product_is_refused() {
        let mut s = Snapshot::new();
        let mut f = fixture("product_info_pd");
        f.payload[0] = 13; // DELTA Max
        s.ingest(&f, Instant::now());
        assert!(s.ingest(&fixture("pd"), Instant::now()).is_none());
    }

    #[test]
    fn replies_to_the_two_get_requests() {
        let mut s = loaded();
        s.ingest(&fixture("dc_in_current"), Instant::now());
        s.ingest(&fixture("dc_in_type"), Instant::now());
        assert_eq!(s.int("reply_dc_in_current_ma"), Some(8000));
        assert_eq!(s.int("reply_dc_in_type"), Some(0));
    }

    #[test]
    fn derived_values() {
        let s = loaded();
        assert!(s.num("calc_battery_level").is_some());
        assert!(s.num("calc_battery_power").is_some());
        assert_eq!(s.int("calc_problem"), Some(0));
    }
}
