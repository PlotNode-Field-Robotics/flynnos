//! Every control of the DELTA Pro, how its frame is built, how it is
//! range-checked, and what the unit must report afterwards for the write to
//! count as confirmed. Frame layouts are from the earlier Home Assistant
//! integration for this protocol and the BLE library for the same raw
//! structs (see `docs/design/ecoflow-wifi.md`); each is marked there as
//! confirmed on the real unit or from source only.
//!
//! Power off (2/32/41) is a button, not one of `CONTROLS`: it has no state,
//! and nothing the unit sends says that it is off, so it is never confirmed
//! (see `Plan::link_drop`).
//! Left out on purpose (loses settings): factory reset (2/32/3). Left out
//! because the unit does not report them back, so a write could not be
//! confirmed: solar priority (2/32/92), DC standby time (5/32/84), fan mode
//! (4/32/73).

use crate::entities::Conv;
use crate::frame::encode;
use crate::snapshot::{BlockId, Snapshot};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Switch,
    Number {
        min: i64,
        max: i64,
        step: i64,
        unit: &'static str,
    },
    Select(&'static [(&'static str, i64)]),
}

#[derive(Clone, Copy, Debug)]
pub struct Control {
    pub key: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    /// Flat state key the control's state is read from.
    pub from: &'static str,
    pub conv: Conv,
    pub icon: &'static str,
}

pub const AC_FREQ: &[(&str, i64)] = &[("50 Hz", 1), ("60 Hz", 2)];
pub const SCREEN_TIMEOUT: &[(&str, i64)] = &[
    ("Never", 0),
    ("10 s", 10),
    ("30 s", 30),
    ("1 min", 60),
    ("5 min", 300),
    ("30 min", 1800),
];
pub const UNIT_TIMEOUT: &[(&str, i64)] = &[
    ("Never", 0),
    ("30 min", 30),
    ("1 hour", 60),
    ("2 hours", 120),
    ("6 hours", 360),
    ("12 hours", 720),
];
pub const AC_TIMEOUT: &[(&str, i64)] = &[
    ("Never", 0),
    ("2 hours", 120),
    ("4 hours", 240),
    ("6 hours", 360),
    ("12 hours", 720),
    ("24 hours", 1440),
];
pub const DC_MODE: &[(&str, i64)] = &[("Auto", 0), ("Solar", 1), ("Car", 2)];

const fn sw(
    key: &'static str,
    name: &'static str,
    from: &'static str,
    conv: Conv,
    icon: &'static str,
) -> Control {
    Control {
        key,
        name,
        kind: Kind::Switch,
        from,
        conv,
        icon,
    }
}
const fn num(
    key: &'static str,
    name: &'static str,
    (min, max, step): (i64, i64, i64),
    unit: &'static str,
    from: &'static str,
    conv: Conv,
    icon: &'static str,
) -> Control {
    Control {
        key,
        name,
        kind: Kind::Number {
            min,
            max,
            step,
            unit,
        },
        from,
        conv,
        icon,
    }
}
const fn sel(
    key: &'static str,
    name: &'static str,
    o: &'static [(&'static str, i64)],
    from: &'static str,
    icon: &'static str,
) -> Control {
    Control {
        key,
        name,
        kind: Kind::Select(o),
        from,
        conv: Conv::Label(o),
        icon,
    }
}

pub const CONTROLS: &[Control] = &[
    sw(
        "ac_out",
        "AC output",
        "inv_cfg_ac_en",
        Conv::Nz,
        "mdi:power-socket-us",
    ),
    sw(
        "xboost",
        "X-Boost",
        "inv_cfg_xboost",
        Conv::Nz,
        "mdi:rocket-launch",
    ),
    sw(
        "ac_charging",
        "AC charging",
        "inv_pause",
        Conv::Zero,
        "mdi:transmission-tower-import",
    ),
    sw(
        "dc12_out",
        "12 V car output",
        "mppt_car_state",
        Conv::Nz,
        "mdi:car-battery",
    ),
    sw("beeper", "Beeper", "pd_beep", Conv::Zero, "mdi:volume-high"),
    sw(
        "ac_always_on",
        "AC always on",
        "pd_ac_auto",
        Conv::Nz,
        "mdi:power-plug",
    ),
    sw(
        "energy_backup",
        "Backup reserve",
        "pd_backup_en",
        Conv::Nz,
        "mdi:battery-lock",
    ),
    sw(
        "screen_auto",
        "Screen brightness auto",
        "pd_lcd_brightness",
        Conv::Bit7,
        "mdi:brightness-auto",
    ),
    num(
        "ac_charge_speed",
        "AC charging speed",
        (200, 3000, 100),
        "W",
        "inv_slow_w",
        Conv::Id,
        "mdi:car-speed-limiter",
    ),
    num(
        "charge_limit",
        "Charge limit",
        (30, 100, 1),
        "%",
        "ems_max_soc",
        Conv::Id,
        "mdi:battery-arrow-up",
    ),
    num(
        "discharge_limit",
        "Discharge limit",
        (0, 30, 1),
        "%",
        "ems_min_dsg_soc",
        Conv::Id,
        "mdi:battery-arrow-down-outline",
    ),
    num(
        "generator_start",
        "Generator auto start level",
        (0, 30, 1),
        "%",
        "ems_gen_start",
        Conv::Id,
        "mdi:engine-outline",
    ),
    num(
        "generator_stop",
        "Generator auto stop level",
        (50, 100, 1),
        "%",
        "ems_gen_stop",
        Conv::Id,
        "mdi:engine-off-outline",
    ),
    num(
        "dc_charge_current",
        "DC (car) charging current",
        (4, 8, 2),
        "A",
        "mppt_cfg_dc_chg_ma",
        Conv::Div(1000.0),
        "mdi:current-dc",
    ),
    num(
        "screen_brightness",
        "Screen brightness",
        (0, 100, 1),
        "%",
        "pd_lcd_brightness",
        Conv::Low7,
        "mdi:brightness-6",
    ),
    num(
        "ac_always_on_level",
        "AC always-on minimum level",
        (0, 100, 1),
        "%",
        "pd_min_ac_out_soc",
        Conv::Id,
        "mdi:battery-lock-open",
    ),
    num(
        "backup_level",
        "Backup reserve level",
        (0, 100, 1),
        "%",
        "pd_backup_soc",
        Conv::Id,
        "mdi:battery-heart",
    ),
    sel(
        "ac_frequency",
        "AC frequency",
        AC_FREQ,
        "inv_cfg_freq",
        "mdi:sine-wave",
    ),
    sel(
        "screen_timeout",
        "Screen timeout",
        SCREEN_TIMEOUT,
        "pd_lcd_off_s",
        "mdi:timer-settings",
    ),
    sel(
        "unit_timeout",
        "Unit standby timeout",
        UNIT_TIMEOUT,
        "pd_standby_min",
        "mdi:timer-settings",
    ),
    sel(
        "ac_standby_timeout",
        "AC standby timeout",
        AC_TIMEOUT,
        "inv_standby_min",
        "mdi:timer-settings",
    ),
    sel(
        "dc_input_mode",
        "DC input mode",
        DC_MODE,
        "mppt_cfg_chg_type",
        "mdi:solar-power",
    ),
];

pub fn find(key: &str) -> Option<&'static Control> {
    CONTROLS.iter().find(|c| c.key == key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Eq(i64),
    Bit7(bool),
    Low7(i64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect {
    pub block: BlockId,
    pub key: &'static str,
    pub want: Want,
}

impl Expect {
    /// The unit has pushed a newer frame of the block, and it shows the wanted value.
    pub fn holds(&self, s: &Snapshot, since: Instant) -> bool {
        if !s.fresh_since(self.block, since) {
            return false;
        }
        let Some(v) = s.int(self.key) else {
            return false;
        };
        match self.want {
            Want::Eq(w) => v == w,
            Want::Bit7(b) => (v & 0x80 != 0) == b,
            Want::Low7(w) => v & 0x7f == w,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub key: &'static str,
    /// The value as sent, for the log.
    pub shown: String,
    pub frame: Vec<u8>,
    /// Pushed values that must show up for the write to count as confirmed.
    /// Empty only for power off (`link_drop`).
    pub expect: Vec<Expect>,
    /// Power off: the link is expected to drop, and that confirms nothing. The
    /// outcome is unknown, or that the unit is still on; never confirmed off.
    pub link_drop: bool,
    /// What the state said before the write, for the log.
    pub old: Option<i64>,
}

impl Plan {
    /// Confirmed by pushed values. Never true for power off, whose `expect` is
    /// empty (an empty list would otherwise count as confirmed at once).
    pub fn confirmed_by(&self, s: &Snapshot, since: Instant) -> bool {
        !self.link_drop && !self.expect.is_empty() && self.expect.iter().all(|e| e.holds(s, since))
    }
}

/// The power-off button: key, the only payload that presses it, and the frame.
pub const POWER_OFF: &str = "power_off";
pub const POWER_OFF_PRESS: &str = "PRESS";
/// `dst 2, cmd_set 32, cmd_id 41` with a u16: vwt12eh8 `send.close(value)`.
/// Nothing in vwt12eh8 calls it, so the meaning of the u16 is not documented
/// anywhere we found; 0 is sent. Confirmed only by the live test.
pub const POWER_OFF_ARG: u16 = 0;

/// Power off. Takes exactly `PRESS` (what Home Assistant's button sends), so a
/// stray `ON`, `1` or empty payload can never switch the unit off.
pub fn plan_power_off(text: &str, s: &Snapshot) -> Result<Plan, String> {
    if !s.ready() {
        return Err("the unit's state is not known yet".into());
    }
    if text.trim() != POWER_OFF_PRESS {
        return Err(format!("power off takes only `{POWER_OFF_PRESS}`"));
    }
    Ok(Plan {
        key: POWER_OFF,
        shown: POWER_OFF_PRESS.into(),
        frame: encode(2, 32, 41, &POWER_OFF_ARG.to_le_bytes()),
        expect: Vec::new(),
        link_drop: true,
        old: None,
    })
}

fn parse_bool(t: &str) -> Result<bool, String> {
    match t.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        o => Err(format!("`{o}` is not ON or OFF")),
    }
}

fn parse_int(t: &str) -> Result<i64, String> {
    let x: f64 = t
        .trim()
        .parse()
        .map_err(|_| format!("`{}` is not a number", t.trim()))?;
    if !x.is_finite() || (x - x.round()).abs() > 1e-9 {
        return Err(format!("`{}` is not a whole number", t.trim()));
    }
    Ok(x.round() as i64)
}

/// Allowed range right now, for the controls whose limits depend on the unit.
fn dynamic(key: &str, min: i64, max: i64, s: &Snapshot) -> Result<(i64, i64), String> {
    match key {
        "ac_charge_speed" => {
            let rated = s
                .int("inv_chg_rated_w")
                .ok_or("the inverter state is not known yet")?;
            let volts = s
                .num("inv_cfg_out_v")
                .ok_or("the inverter state is not known yet")?;
            let top = if rated > 200 {
                rated
            } else if volts >= 200.0 {
                2900
            } else {
                1800
            };
            Ok((min, top.min(max)))
        }
        "backup_level" => {
            let lo = s
                .int("ems_min_dsg_soc")
                .ok_or("the battery limits are not known yet")?;
            let hi = s
                .int("ems_max_soc")
                .ok_or("the battery limits are not known yet")?;
            Ok((lo.max(min), hi.min(max)))
        }
        "charge_limit" => {
            let lo = s.int("ems_min_dsg_soc").unwrap_or(0);
            Ok((min.max(lo + 1), max))
        }
        "discharge_limit" => {
            let hi = s.int("ems_max_soc").unwrap_or(100);
            Ok((min, max.min(hi - 1)))
        }
        _ => Ok((min, max)),
    }
}

fn need(s: &Snapshot, key: &str) -> Result<i64, String> {
    s.int(key).ok_or_else(|| format!("{key} is not known yet"))
}

fn u16le(v: i64) -> [u8; 2] {
    (v as u16).to_le_bytes()
}

/// Check a request and build its frame. Nothing is sent here.
pub fn plan(key: &str, text: &str, s: &Snapshot) -> Result<Plan, String> {
    if key == POWER_OFF {
        return plan_power_off(text, s);
    }
    let c = find(key).ok_or_else(|| format!("unknown control `{key}`"))?;
    if !s.ready() {
        return Err("the unit's state is not known yet".into());
    }
    // v is the number to send; for switches 1 or 0.
    let (v, shown) = match c.kind {
        Kind::Switch => {
            let b = parse_bool(text)?;
            (i64::from(b), if b { "ON" } else { "OFF" }.to_string())
        }
        Kind::Number {
            min,
            max,
            step,
            unit,
        } => {
            let v = parse_int(text)?;
            let (lo, hi) = dynamic(c.key, min, max, s)?;
            if v < lo || v > hi {
                return Err(format!("{v}{unit} is outside {lo} to {hi}{unit}"));
            }
            if (v - min) % step != 0 {
                return Err(format!(
                    "{v}{unit} is not a multiple of {step}{unit} from {min}"
                ));
            }
            (v, format!("{v}{unit}"))
        }
        Kind::Select(opts) => {
            let t = text.trim();
            let hit = opts
                .iter()
                .find(|(l, _)| l.eq_ignore_ascii_case(t))
                .map(|(_, n)| *n)
                .or_else(|| {
                    t.parse::<i64>()
                        .ok()
                        .filter(|n| opts.iter().any(|(_, o)| o == n))
                });
            let n = hit.ok_or_else(|| {
                format!(
                    "`{t}` is not one of {}",
                    opts.iter().map(|(l, _)| *l).collect::<Vec<_>>().join(", ")
                )
            })?;
            (
                n,
                opts.iter()
                    .find(|(_, o)| *o == n)
                    .map_or(String::new(), |(l, _)| (*l).to_string()),
            )
        }
    };
    let b = v as u8;
    let ff = 0xffu8;
    let ex = |block, key, want| Expect { block, key, want };
    use BlockId::*;
    // (dst, cmd_set, cmd_id, data, expectations)
    let (dst, id, data, expect): (u8, u8, Vec<u8>, Vec<Expect>) = match c.key {
        "ac_out" => (
            4,
            66,
            vec![b, ff, ff, ff, ff, ff, ff],
            vec![ex(Inv, "inv_cfg_ac_en", Want::Eq(v))],
        ),
        "xboost" => (
            4,
            66,
            vec![ff, b, ff, ff, ff, ff, ff],
            vec![ex(Inv, "inv_cfg_xboost", Want::Eq(v))],
        ),
        "ac_frequency" => (
            4,
            66,
            vec![ff, ff, ff, ff, ff, ff, b],
            vec![ex(Inv, "inv_cfg_freq", Want::Eq(v))],
        ),
        // AC charging on = not paused.
        "ac_charging" => (
            4,
            69,
            vec![ff, ff, ff, ff, 1 - b],
            vec![ex(Inv, "inv_pause", Want::Eq(1 - v))],
        ),
        "ac_charge_speed" => {
            let w = u16le(v);
            (
                4,
                69,
                vec![ff, ff, w[0], w[1], ff],
                vec![ex(Inv, "inv_slow_w", Want::Eq(v))],
            )
        }
        "ac_standby_timeout" => (
            4,
            153,
            u16le(v).to_vec(),
            vec![ex(Inv, "inv_standby_min", Want::Eq(v))],
        ),
        "dc12_out" => (
            5,
            81,
            vec![b],
            vec![ex(Mppt, "mppt_car_state", Want::Eq(v))],
        ),
        "dc_charge_current" => (
            5,
            71,
            ((v * 1000) as u32).to_le_bytes().to_vec(),
            vec![ex(Mppt, "mppt_cfg_dc_chg_ma", Want::Eq(v * 1000))],
        ),
        "dc_input_mode" => (
            5,
            82,
            vec![b],
            vec![ex(Mppt, "mppt_cfg_chg_type", Want::Eq(v))],
        ),
        // The unit reports 0 for "beeper on".
        "beeper" => (2, 38, vec![1 - b], vec![ex(Pd, "pd_beep", Want::Eq(1 - v))]),
        "screen_timeout" => {
            let t = u16le(v);
            (
                2,
                39,
                vec![t[0], t[1], ff],
                vec![ex(Pd, "pd_lcd_off_s", Want::Eq(v))],
            )
        }
        "screen_brightness" => {
            let auto = need(s, "pd_lcd_brightness")? & 0x80;
            (
                2,
                39,
                vec![ff, ff, (v as u8) | auto as u8],
                vec![ex(Pd, "pd_lcd_brightness", Want::Low7(v))],
            )
        }
        "screen_auto" => {
            let low = need(s, "pd_lcd_brightness")? & 0x7f;
            let byte = (low as u8) | if v == 1 { 0x80 } else { 0 };
            (
                2,
                39,
                vec![ff, ff, byte],
                vec![ex(Pd, "pd_lcd_brightness", Want::Bit7(v == 1))],
            )
        }
        "unit_timeout" => (
            2,
            33,
            u16le(v).to_vec(),
            vec![ex(Pd, "pd_standby_min", Want::Eq(v))],
        ),
        "ac_always_on" => {
            let lvl = need(s, "pd_min_ac_out_soc")?;
            (
                2,
                95,
                vec![b, lvl as u8],
                vec![ex(Pd, "pd_ac_auto", Want::Eq(v))],
            )
        }
        "ac_always_on_level" => {
            let en = need(s, "pd_ac_auto")?;
            (
                2,
                95,
                vec![en as u8, b],
                vec![ex(Pd, "pd_min_ac_out_soc", Want::Eq(v))],
            )
        }
        "energy_backup" => {
            let lvl = match need(s, "pd_backup_soc")? {
                0 => 50,
                n => n,
            };
            (
                2,
                94,
                vec![b, lvl as u8, 0, 0],
                vec![ex(Pd, "pd_backup_en", Want::Eq(v))],
            )
        }
        "backup_level" => {
            if need(s, "pd_backup_en")? != 1 {
                return Err("turn Backup reserve on first".into());
            }
            (
                2,
                94,
                vec![1, b, 0, 0],
                vec![ex(Pd, "pd_backup_soc", Want::Eq(v))],
            )
        }
        "charge_limit" => (3, 49, vec![b], vec![ex(Ems, "ems_max_soc", Want::Eq(v))]),
        "discharge_limit" => (
            3,
            51,
            vec![b],
            vec![ex(Ems, "ems_min_dsg_soc", Want::Eq(v))],
        ),
        "generator_start" => (3, 52, vec![b], vec![ex(Ems, "ems_gen_start", Want::Eq(v))]),
        "generator_stop" => (3, 53, vec![b], vec![ex(Ems, "ems_gen_stop", Want::Eq(v))]),
        other => return Err(format!("control `{other}` has no frame")),
    };
    Ok(Plan {
        key: c.key,
        shown,
        frame: encode(dst, 32, id, &data),
        expect,
        link_drop: false,
        old: s.int(c.from),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FrameReader, to_hex};
    use crate::snapshot::testutil::loaded;
    use std::collections::HashSet;

    fn p(key: &str, v: &str) -> Result<Plan, String> {
        plan(key, v, &loaded())
    }

    fn body(pl: &Plan) -> (u8, u8, u8, Vec<u8>) {
        let mut r = FrameReader::new();
        r.push(&pl.frame);
        let f = r.next_frame().expect("a valid frame");
        (f.dst, f.cmd_set, f.cmd_id, f.payload)
    }

    #[test]
    fn keys_unique_and_every_key_has_a_frame() {
        let mut seen = HashSet::new();
        for c in CONTROLS {
            assert!(seen.insert(c.key));
        }
        for c in CONTROLS {
            let ok = match c.kind {
                Kind::Switch => "ON".to_string(),
                Kind::Number { min, .. } => min.to_string(),
                Kind::Select(o) => o[0].0.to_string(),
            };
            // The state-dependent ones need a sane state; the fixture has one.
            let r = p(c.key, &ok);
            if c.key == "backup_level" {
                assert!(r.is_err(), "backup is off in the fixture");
                continue;
            }
            assert!(r.is_ok(), "{}: {:?}", c.key, r.err());
        }
    }

    #[test]
    fn frames_match_the_reference_builders() {
        // ac_out OFF: 4/32/66 [0, ff x6]
        assert_eq!(
            body(&p("ac_out", "off").unwrap()),
            (4, 32, 66, vec![0, 255, 255, 255, 255, 255, 255])
        );
        assert_eq!(
            body(&p("xboost", "ON").unwrap()).3,
            vec![255, 1, 255, 255, 255, 255, 255]
        );
        assert_eq!(
            body(&p("ac_frequency", "50 Hz").unwrap()).3,
            vec![255, 255, 255, 255, 255, 255, 1]
        );
        // paused when AC charging is switched off
        assert_eq!(
            body(&p("ac_charging", "OFF").unwrap()),
            (4, 32, 69, vec![255, 255, 255, 255, 1])
        );
        assert_eq!(
            body(&p("ac_charge_speed", "1000").unwrap()),
            (4, 32, 69, vec![255, 255, 0xe8, 0x03, 255])
        );
        assert_eq!(
            body(&p("ac_standby_timeout", "2 hours").unwrap()),
            (4, 32, 153, vec![120, 0])
        );
        assert_eq!(body(&p("dc12_out", "ON").unwrap()), (5, 32, 81, vec![1]));
        assert_eq!(
            body(&p("dc_charge_current", "6").unwrap()),
            (5, 32, 71, vec![0x70, 0x17, 0, 0])
        );
        assert_eq!(
            body(&p("dc_input_mode", "Solar").unwrap()),
            (5, 32, 82, vec![1])
        );
        // beeper ON sends 0
        assert_eq!(body(&p("beeper", "ON").unwrap()), (2, 32, 38, vec![0]));
        assert_eq!(body(&p("beeper", "OFF").unwrap()).3, vec![1]);
        assert_eq!(
            body(&p("screen_timeout", "5 min").unwrap()),
            (2, 32, 39, vec![0x2c, 0x01, 255])
        );
        assert_eq!(
            body(&p("unit_timeout", "1 hour").unwrap()),
            (2, 32, 33, vec![60, 0])
        );
        assert_eq!(
            body(&p("charge_limit", "90").unwrap()),
            (3, 32, 49, vec![90])
        );
        assert_eq!(
            body(&p("discharge_limit", "10").unwrap()),
            (3, 32, 51, vec![10])
        );
        assert_eq!(
            body(&p("generator_start", "5").unwrap()),
            (3, 32, 52, vec![5])
        );
        assert_eq!(
            body(&p("generator_stop", "80").unwrap()),
            (3, 32, 53, vec![80])
        );
        assert_eq!(
            body(&p("energy_backup", "ON").unwrap()),
            (2, 32, 94, vec![1, 80, 0, 0])
        );
        // the fixture has AC always-on enabled with a 20% minimum
        assert_eq!(
            body(&p("ac_always_on", "OFF").unwrap()),
            (2, 32, 95, vec![0, 20])
        );
        assert_eq!(
            body(&p("ac_always_on_level", "30").unwrap()),
            (2, 32, 95, vec![1, 30])
        );
        assert!(to_hex(&p("ac_out", "ON").unwrap().frame).starts_with("aa02070"));
    }

    #[test]
    fn screen_brightness_keeps_the_auto_bit() {
        // fixture: brightness byte is 100 (auto off)
        assert_eq!(
            body(&p("screen_brightness", "40").unwrap()).3,
            vec![255, 255, 40]
        );
        assert_eq!(
            body(&p("screen_auto", "ON").unwrap()).3,
            vec![255, 255, 100 | 0x80]
        );
        let pl = p("screen_auto", "ON").unwrap();
        assert_eq!(pl.expect[0].want, Want::Bit7(true));
    }

    #[test]
    fn range_and_step_checks() {
        for (k, v) in [
            ("charge_limit", "29"),
            ("charge_limit", "101"),
            ("discharge_limit", "31"),
            ("generator_start", "31"),
            ("generator_stop", "49"),
            ("dc_charge_current", "5"),
            ("dc_charge_current", "10"),
            ("ac_charge_speed", "100"),
            ("ac_charge_speed", "1850"),
            // the fixture is a 120 V unit: 1800 W is the top
            ("ac_charge_speed", "1900"),
            ("screen_brightness", "101"),
            ("ac_out", "maybe"),
            ("charge_limit", "abc"),
            ("charge_limit", "90.5"),
            ("screen_timeout", "2 min"),
            ("nope", "1"),
        ] {
            assert!(p(k, v).is_err(), "{k}={v} should be refused");
        }
        assert!(p("ac_charge_speed", "1800").is_ok());
        assert!(p("charge_limit", "30").is_ok());
        assert!(p("screen_timeout", "300").is_ok(), "the number works too");
    }

    #[test]
    fn nothing_is_planned_before_the_state_is_known() {
        let s = Snapshot::new();
        assert!(plan("ac_out", "OFF", &s).is_err());
        assert!(plan(POWER_OFF, POWER_OFF_PRESS, &s).is_err());
    }

    #[test]
    fn power_off_is_2_32_41_and_needs_press() {
        let pl = p(POWER_OFF, "PRESS").unwrap();
        assert_eq!(body(&pl), (2, 32, 41, vec![0, 0]));
        assert!(pl.link_drop && pl.expect.is_empty());
        // never confirmed by pushed values, however fresh
        assert!(!pl.confirmed_by(
            &loaded(),
            Instant::now() - std::time::Duration::from_secs(60)
        ));
        for bad in ["", "ON", "on", "1", "press", "PRESS PRESS", "OFF"] {
            assert!(p(POWER_OFF, bad).is_err(), "{bad:?}");
        }
        assert!(p(POWER_OFF, " PRESS ").is_ok());
        assert!(find(POWER_OFF).is_none(), "not a stateful control");
    }

    #[test]
    fn factory_reset_has_no_frame() {
        for k in ["factory_reset", "reset"] {
            assert!(p(k, "PRESS").is_err());
        }
        for c in CONTROLS {
            let v = match c.kind {
                Kind::Switch => "ON".to_string(),
                Kind::Number { min, .. } => min.to_string(),
                Kind::Select(o) => o[0].0.to_string(),
            };
            if let Ok(pl) = p(c.key, &v) {
                let (dst, _, id, _) = body(&pl);
                assert!(!(dst == 2 && (id == 3 || id == 41)), "{}", c.key);
            }
        }
    }

    #[test]
    fn expectations_need_a_fresh_frame_with_the_value() {
        let s = loaded();
        let pl = p("charge_limit", "100").unwrap();
        let before = Instant::now() + std::time::Duration::from_secs(5);
        assert!(
            !pl.expect[0].holds(&s, before),
            "frame older than the write"
        );
        assert!(pl.expect[0].holds(&s, Instant::now() - std::time::Duration::from_secs(5)));
        let pl = p("charge_limit", "90").unwrap();
        assert!(!pl.expect[0].holds(&s, Instant::now() - std::time::Duration::from_secs(5)));
    }
}
