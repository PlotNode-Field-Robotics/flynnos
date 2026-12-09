//! Field layouts of the DELTA Pro status frames, as data. All integers are
//! little endian. A payload shorter than its layout decodes as far as it goes
//! (firmware differs in how many trailing fields it sends).
//!
//! Sources and what was confirmed on a real unit are in
//! `docs/design/ecoflow-wifi.md`.

use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub enum Ty {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    /// Four bytes, shown reversed as `a.b.c.d`.
    Ver,
    /// Bytes skipped.
    Skip(usize),
    /// Bytes kept as hex text.
    Raw(usize),
}

impl Ty {
    pub const fn size(self) -> usize {
        match self {
            Ty::U8 | Ty::I8 => 1,
            Ty::U16 | Ty::I16 => 2,
            Ty::U32 | Ty::I32 | Ty::F32 | Ty::Ver => 4,
            Ty::Skip(n) | Ty::Raw(n) => n,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub ty: Ty,
    /// Divide the raw integer by this (1.0 = leave as is).
    pub div: f64,
}

const fn f(name: &'static str, ty: Ty) -> Field {
    Field { name, ty, div: 1.0 }
}
const fn d(name: &'static str, ty: Ty, div: f64) -> Field {
    Field { name, ty, div }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    I(i64),
    F(f64),
    S(String),
}

impl Val {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::I(i) => Some(*i as f64),
            Val::F(x) => Some(*x),
            Val::S(_) => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::I(i) => Some(*i),
            Val::F(x) => Some(x.round() as i64),
            Val::S(_) => None,
        }
    }
    pub fn to_json(&self) -> Value {
        match self {
            Val::I(i) => json!(i),
            Val::F(x) => json!(x),
            Val::S(s) => json!(s),
        }
    }
}

/// Decoded fields by name.
pub type Block = BTreeMap<String, Val>;

fn le(d: &[u8]) -> u64 {
    d.iter().rev().fold(0u64, |a, &b| (a << 8) | u64::from(b))
}

pub fn decode(layout: &[Field], data: &[u8]) -> Block {
    let mut out = Block::new();
    let mut i = 0;
    for fld in layout {
        let n = fld.ty.size();
        if i + n > data.len() {
            break;
        }
        let s = &data[i..i + n];
        i += n;
        let v = match fld.ty {
            Ty::Skip(_) => continue,
            Ty::U8 | Ty::U16 | Ty::U32 => num(le(s) as i64, fld.div),
            Ty::I8 => num(i64::from(s[0] as i8), fld.div),
            Ty::I16 => num(i64::from(le(s) as u16 as i16), fld.div),
            Ty::I32 => num(i64::from(le(s) as u32 as i32), fld.div),
            Ty::F32 => {
                let x = f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]]));
                Val::F((x * 100.0).round() / 100.0)
            }
            Ty::Ver => Val::S(format!("{}.{}.{}.{}", s[3], s[2], s[1], s[0])),
            Ty::Raw(_) => Val::S(crate::frame::to_hex(s)),
        };
        out.insert(fld.name.to_string(), v);
    }
    out
}

fn num(raw: i64, div: f64) -> Val {
    if div == 1.0 {
        Val::I(raw)
    } else {
        Val::F(raw as f64 / div)
    }
}

use Ty::*;

/// Power-delivery board, (src 2, set 32, id 2), 121 bytes, pushed about every 3 s.
pub const PD: &[Field] = &[
    f("pd_model", U8),
    f("pd_err", U32),
    f("pd_ver", Ver),
    f("pd_wifi_ver", Ver),
    f("pd_wifi_auto_recovery", U8),
    f("pd_soc", U8),
    f("pd_out_w", U16),
    f("pd_in_w", U16),
    f("pd_remain_min", I32),
    f("pd_beep", U8),
    f("pd_dc_out_state", U8),
    f("pd_usb1_w", U8),
    f("pd_usb2_w", U8),
    f("pd_qc1_w", U8),
    f("pd_qc2_w", U8),
    f("pd_typec1_w", U8),
    f("pd_typec2_w", U8),
    f("pd_typec1_temp", I8),
    f("pd_typec2_temp", I8),
    f("pd_car_state", U8),
    f("pd_car_w", U8),
    f("pd_car_temp", I8),
    f("pd_standby_min", U16),
    f("pd_lcd_off_s", U16),
    f("pd_lcd_brightness", U8),
    f("pd_e_car_in", U32),
    f("pd_e_mppt_in", U32),
    f("pd_e_ac_in", U32),
    f("pd_e_car_out", U32),
    f("pd_e_ac_out", U32),
    f("pd_t_usb", U32),
    f("pd_t_usbqc", U32),
    f("pd_t_typec", U32),
    f("pd_t_car_out", U32),
    f("pd_t_ac_out", U32),
    f("pd_t_car_in", U32),
    f("pd_t_mppt", U32),
    f("_pd_reserved", Skip(2)),
    f("pd_ext_rj45", U8),
    f("pd_ext_3p8", U8),
    f("pd_ext_4p8", U8),
    f("pd_sys_chg_dsg", U8),
    f("pd_wifi_rssi", U8),
    f("pd_wireless_w", U8),
    f("pd_screen_state", Raw(14)),
    f("pd_ac_auto", U8),
    f("pd_min_ac_out_soc", U8),
    f("pd_ac_out_pause", U8),
    f("pd_backup_en", U8),
    f("pd_backup_soc", U8),
    f("pd_hysteresis", U8),
    f("pd_relay_count", U32),
];

/// Energy management, (src 3, set 32, id 2), 55 bytes, pushed about every second.
pub const EMS: &[Field] = &[
    f("ems_chg_state", U8),
    f("ems_chg_cmd", U8),
    f("ems_dsg_cmd", U8),
    d("ems_chg_vol", U32, 1000.0),
    d("ems_chg_amp", U32, 1000.0),
    f("ems_fan", U8),
    f("ems_max_soc", U8),
    f("ems_bms_model", U8),
    f("ems_lcd_soc", U8),
    f("ems_ups", U8),
    f("ems_warn", U8),
    f("ems_chg_remain_min", U32),
    f("ems_dsg_remain_min", U32),
    f("ems_normal", U8),
    f("ems_soc_f32", F32),
    f("ems_bms_conn", Raw(3)),
    f("ems_max_avail", U8),
    f("ems_open_idx", U8),
    d("ems_vmin", U32, 1000.0),
    d("ems_vmax", U32, 1000.0),
    f("ems_min_dsg_soc", U8),
    f("ems_gen_start", U8),
    f("ems_gen_stop", U8),
    f("ems_tail", Raw(9)),
];

/// Inverter, (src 4, set 32, id 2), 72 bytes, pushed about every 3 s.
pub const INV: &[Field] = &[
    f("inv_err", U32),
    f("inv_ver", Ver),
    f("inv_charger_type", U8),
    f("inv_in_w", U16),
    f("inv_out_w", U16),
    f("inv_type", U8),
    d("inv_out_v", U32, 1000.0),
    d("inv_out_a", U32, 1000.0),
    f("inv_out_hz", U8),
    d("inv_acin_v", U32, 1000.0),
    d("inv_acin_a", U32, 1000.0),
    f("inv_acin_hz", U8),
    f("inv_out_temp", I16),
    d("inv_dcin_v", U32, 1000.0),
    d("inv_dcin_a", U32, 1000.0),
    f("inv_dcin_temp", I16),
    f("inv_fan", U8),
    f("inv_cfg_ac_en", U8),
    f("inv_cfg_xboost", U8),
    d("inv_cfg_out_v", U32, 1000.0),
    f("inv_cfg_freq", U8),
    f("inv_work_mode", U8),
    f("inv_pause", U8),
    f("inv_chg_mode", U8),
    f("inv_fast_w", U16),
    f("inv_slow_w", U16),
    f("inv_standby_min", U16),
    f("inv_discharge_type", U8),
    f("inv_passby_auto", U8),
    f("inv_balance_mode", U8),
    f("inv_chg_rated_w", U16),
    f("inv_gfci", U8),
    f("inv_tail", Raw(5)),
];

/// Solar / DC input board, (src 5, set 32, id 2), 66 bytes here (longer on
/// other firmware), pushed about every 3 s.
pub const MPPT: &[Field] = &[
    f("mppt_fault", U32),
    f("mppt_ver", Ver),
    d("mppt_in_v", U32, 10.0),
    d("mppt_in_a", U32, 100.0),
    d("mppt_in_w", U16, 10.0),
    d("mppt_out_v", U32, 10.0),
    d("mppt_out_a", U32, 100.0),
    d("mppt_out_w", U16, 10.0),
    f("mppt_temp", I16),
    f("mppt_xt60_type", U8),
    f("mppt_cfg_chg_type", U8),
    f("mppt_chg_type", U8),
    f("mppt_chg_state", U8),
    d("mppt_a12_v", U32, 1000.0),
    d("mppt_a12_a", U32, 1000.0),
    f("mppt_a12_w", U16),
    d("mppt_car_v", U32, 10.0),
    d("mppt_car_a", U32, 100.0),
    d("mppt_car_w", U16, 10.0),
    f("mppt_car_temp", I16),
    f("mppt_car_state", U8),
    f("mppt_dc24_temp", I16),
    f("mppt_dc24_state", U8),
    f("mppt_chg_pause", U8),
    f("mppt_cfg_dc_chg_ma", U32),
    f("mppt_beep", U8),
    f("mppt_cfg_ac_en", U8),
    f("mppt_cfg_xboost", U8),
    d("mppt_cfg_ac_out_v", U32, 1000.0),
    f("mppt_cfg_ac_freq", U8),
    f("mppt_cfg_chg_w", U16),
    f("mppt_ac_standby_min", U16),
    f("mppt_discharge_type", U8),
    f("mppt_car_standby_min", U16),
    f("mppt_power_standby_min", U16),
    f("mppt_screen_standby_min", U16),
];

/// Battery pack (src 3 = main, src 6 = extras; byte 0 `num` says which),
/// (set 32, id 50), 188 bytes: this fixed part (69 bytes), then cells and temperatures.
pub const BMS: &[Field] = &[
    f("bms_num", U8),
    f("bms_type", U8),
    f("bms_cell_id", U8),
    f("bms_err", U32),
    f("bms_ver", Ver),
    f("bms_soc", U8),
    d("bms_vol", U32, 1000.0),
    d("bms_amp", I32, 1000.0),
    f("bms_temp", I8),
    f("bms_open_idx", U8),
    f("bms_design_mah", U32),
    f("bms_remain_mah", U32),
    f("bms_full_mah", U32),
    f("bms_cycles", U32),
    f("bms_soh", U8),
    d("bms_cell_max_v", U16, 1000.0),
    d("bms_cell_min_v", U16, 1000.0),
    f("bms_cell_max_t", I8),
    f("bms_cell_min_t", I8),
    f("bms_mos_max_t", I8),
    f("bms_mos_min_t", I8),
    f("bms_fault", U8),
    f("bms_bq_stat", U8),
    d("bms_tag_chg_amp", U32, 1000.0),
    f("bms_soc_f32", F32),
    f("bms_in_w", U32),
    f("bms_out_w", U32),
    f("bms_remain_min", U32),
];

/// Bytes of the fixed BMS part.
pub const BMS_FIXED: usize = 69;
/// After the fixed part: 5 bytes, cell count, cells (u16 mV), temperature count,
/// temperatures (u16 degrees C).
const BMS_EXT_SKIP: usize = 5;

/// Cell voltages (volts) and cell temperatures (degrees C) from the part of a
/// BMS payload after the fixed fields. Empty when the payload has none.
pub fn bms_cells(payload: &[u8]) -> (Vec<f64>, Vec<i64>) {
    let mut cells = Vec::new();
    let mut temps = Vec::new();
    let mut i = BMS_FIXED + BMS_EXT_SKIP;
    let Some(&n) = payload.get(i) else {
        return (cells, temps);
    };
    i += 1;
    let n = usize::from(n);
    if n > 32 || i + 2 * n > payload.len() {
        return (cells, temps);
    }
    for k in 0..n {
        let mv = u16::from_le_bytes([payload[i + 2 * k], payload[i + 2 * k + 1]]);
        cells.push(f64::from(mv) / 1000.0);
    }
    i += 2 * n;
    let Some(&t) = payload.get(i) else {
        return (cells, temps);
    };
    i += 1;
    let t = usize::from(t);
    if t > 16 || i + 2 * t > payload.len() {
        return (cells, temps);
    }
    for k in 0..t {
        temps.push(i64::from(i16::from_le_bytes([
            payload[i + 2 * k],
            payload[i + 2 * k + 1],
        ])));
    }
    (cells, temps)
}

/// One slot of the extra-battery list (frame src 3, set 3, id 14).
#[derive(Clone, Debug, PartialEq)]
pub struct KitEntry {
    pub available: bool,
    pub product: u16,
    pub detail: u16,
    pub real_power_w: i64,
    pub soc: f64,
    pub soc_int: u8,
}

/// Header 5 bytes (protocol version u8, data length u16, slot count u16), then
/// 39-byte entries. The 16-byte serial inside each entry is skipped on purpose.
pub fn decode_kit(p: &[u8]) -> Vec<KitEntry> {
    const ENTRY: usize = 39;
    let mut out = Vec::new();
    if p.len() < 5 {
        return out;
    }
    let slots = usize::from(u16::from_le_bytes([p[3], p[4]])).min(4);
    for k in 0..slots {
        let o = 5 + k * ENTRY;
        let Some(e) = p.get(o..o + ENTRY) else { break };
        out.push(KitEntry {
            available: e[0] != 0,
            product: u16::from_le_bytes([e[17], e[18]]),
            detail: u16::from_le_bytes([e[19], e[20]]),
            real_power_w: i64::from(i32::from_le_bytes([e[30], e[31], e[32], e[33]])),
            soc: (f64::from(f32::from_le_bytes([e[34], e[35], e[36], e[37]])) * 100.0).round()
                / 100.0,
            soc_int: e[38],
        });
    }
    out
}

/// Product id from a product-info frame (`set 1, id 5`): the first two bytes.
pub fn product_of(p: &[u8]) -> Option<u16> {
    (p.len() >= 2).then(|| u16::from_le_bytes([p[0], p[1]]))
}

pub const PRODUCT_DELTA_PRO: u16 = 14;

pub fn size(layout: &[Field]) -> usize {
    layout.iter().map(|x| x.ty.size()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_sizes_match_the_real_frames() {
        assert_eq!(size(PD), 121);
        assert_eq!(size(EMS), 55);
        assert_eq!(size(INV), 72);
        let upto: usize = MPPT
            .iter()
            .take_while(|x| x.name != "mppt_cfg_ac_en")
            .map(|x| x.ty.size())
            .sum();
        assert_eq!(upto, 66);
        assert_eq!(size(BMS), BMS_FIXED);
    }

    #[test]
    fn short_payload_decodes_as_far_as_it_goes() {
        let b = decode(PD, &[2, 1, 0, 0, 0]);
        assert_eq!(b["pd_model"], Val::I(2));
        assert_eq!(b["pd_err"], Val::I(1));
        assert!(!b.contains_key("pd_ver"));
    }

    #[test]
    fn scaling_signs_versions() {
        let b = decode(BMS, &{
            let mut v = vec![0u8; BMS_FIXED];
            v[11] = 50; // soc
            v[12..16].copy_from_slice(&50019u32.to_le_bytes());
            v[16..20].copy_from_slice(&(-607i32).to_le_bytes());
            v[20] = (-3i8) as u8;
            v[7..11].copy_from_slice(&[0x23, 0x05, 0x01, 0x01]);
            v
        });
        assert_eq!(b["bms_vol"], Val::F(50.019));
        assert_eq!(b["bms_amp"], Val::F(-0.607));
        assert_eq!(b["bms_temp"], Val::I(-3));
        assert_eq!(b["bms_ver"], Val::S("1.1.5.35".into()));
    }

    #[test]
    fn cells_and_temps() {
        let mut p = vec![0u8; BMS_FIXED + BMS_EXT_SKIP];
        p.push(2);
        p.extend_from_slice(&3325u16.to_le_bytes());
        p.extend_from_slice(&3331u16.to_le_bytes());
        p.push(1);
        p.extend_from_slice(&17i16.to_le_bytes());
        let (c, t) = bms_cells(&p);
        assert_eq!(c, vec![3.325, 3.331]);
        assert_eq!(t, vec![17]);
        assert_eq!(bms_cells(&[0; 10]), (vec![], vec![]));
        // a count that runs past the end is refused, not panicked on
        let mut q = vec![0u8; BMS_FIXED + BMS_EXT_SKIP];
        q.push(15);
        assert!(bms_cells(&q).0.is_empty());
    }

    #[test]
    fn kit_short_and_product() {
        assert!(decode_kit(&[1]).is_empty());
        assert_eq!(product_of(&[14, 0, 9]), Some(14));
        assert_eq!(product_of(&[14]), None);
    }
}
