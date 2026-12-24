//! The settings registers the map marks R/W (or W), their allowed values, and the
//! checks every write goes through before a frame is built.
//!
//! Enums come from the HotNoob map (Apache-2.0; see NOTICE). The map gives no
//! range for the voltage, current and time registers, so those come from the
//! EG4 3000EHV-48 user manual's LCD setting programs (`Bounds::Manual`, with the
//! program number and page next to each). Page numbers are the printed page
//! numbers of manual rev 1.0.5; V2 manual 1.3.6 has the same options. Only
//! battery overvoltage protection (323) has no LCD program; its bound is
//! `Bounds::Assumed`, up to 66.0 V (a real unit reads 66.0 V).
//!
//! Bounds apply to writes only. A value read from the inverter always decodes
//! and displays, even outside the bounds (enums show `unknown (n)`), and an
//! unknown current value never blocks writing a known one.
//!
//! The manual also ties some settings to each other (bulk >= float, "back to
//! battery" above "back to utility", cut-off below "back to utility"). Those
//! rules are in [`LINKS`] and are checked against the inverter's current values
//! before a write goes out.

use crate::modbus::{Client, Transport};
use std::time::Instant;

#[derive(Debug, PartialEq)]
pub enum Kind {
    /// Only the listed raw values are accepted.
    Enum(&'static [(u16, &'static str)]),
    /// A number in engineering units; the register holds `value / step`.
    Number {
        min: f64,
        max: f64,
        /// The register's unit (0.1 for a 0.1 V register).
        step: f64,
        /// The smallest change the setting accepts, a multiple of `step`
        /// (5 min for the equalization times). Also the HA number's step.
        increment: f64,
        unit: &'static str,
        device_class: Option<&'static str>,
        /// Where the bounds come from.
        bounds: Bounds,
    },
    /// Write-only trigger: the only accepted value is `1`.
    Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bounds {
    /// Stated in the register map.
    Map,
    /// Stated in the EG4 3000EHV-48 user manual (setting programs).
    Manual,
    /// A conservative limit we chose; not stated in the manual.
    Assumed,
}

#[derive(Debug, PartialEq)]
pub struct Reg {
    pub reg: u16,
    /// Stable key, used in MQTT topics and entity ids.
    pub key: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    /// Needs `allow_power_control` as well: it can switch the inverter off.
    pub power: bool,
}

const OUTPUT_MODE: &[(u16, &str)] = &[
    (0, "Single"),
    (1, "Parallel"),
    (2, "3 Phase P1"),
    (3, "3 Phase P2"),
    (4, "3 Phase P3"),
    (5, "Split Phase P1"),
    (6, "Split Phase P2"),
];
const OUTPUT_PRIORITY: &[(u16, &str)] = &[
    (0, "Utility-PV-Battery"),
    (1, "PV-Utility-Battery"),
    (2, "PV-Battery-Utility"),
];
const INPUT_RANGE: &[(u16, &str)] = &[(0, "Wide range"), (1, "Narrow range")];
const BUZZER: &[(u16, &str)] = &[
    (0, "Mute"),
    (1, "Source change, warning or fault"),
    (2, "Warning or fault"),
    (3, "Fault only"),
];
const BACKLIGHT: &[(u16, &str)] = &[(0, "Timed off"), (1, "Always on")];
const AUTO_HOME: &[(u16, &str)] = &[(0, "Stay"), (1, "Return after 1 minute")];
const OFF_ON: &[(u16, &str)] = &[(0, "Off"), (1, "On")];
const RESTART: &[(u16, &str)] = &[(0, "No restart"), (1, "Automatic restart")];
const DISABLE_ENABLE: &[(u16, &str)] = &[(0, "Disable"), (1, "Enable")];
const FREQUENCY: &[(u16, &str)] = &[(5000, "50 Hz"), (6000, "60 Hz")];
const CHARGE_PRIORITY: &[(u16, &str)] = &[
    (0, "Utility priority"),
    (1, "PV priority"),
    (2, "PV and utility equal"),
    (3, "PV only"),
];
const TURN_ON_MODE: &[(u16, &str)] = &[
    (0, "Local or remote"),
    (1, "Local only"),
    (2, "Remote only"),
];
const REMOTE_SWITCH: &[(u16, &str)] = &[(0, "Remote shutdown"), (1, "Remote turn-on")];
/// 320 (0.1 V): manual program 08, p. 20: 110, 115 or 120 V only.
const OUTPUT_VOLTAGE: &[(u16, &str)] = &[(1100, "110 V"), (1150, "115 V"), (1200, "120 V")];
const fn volts(min: f64, max: f64, bounds: Bounds) -> Kind {
    Kind::Number {
        min,
        max,
        step: 0.1,
        increment: 0.1,
        unit: "V",
        device_class: Some("voltage"),
        bounds,
    }
}
/// Charging currents, 0.1 A registers. The LCD programs offer 10 A steps, but a
/// real unit holds values off that grid (79.0 A was read from a bench unit), so
/// these are numbers on 0.1 A, never enums.
const fn amps(min: f64, max: f64) -> Kind {
    Kind::Number {
        min,
        max,
        step: 0.1,
        increment: 0.1,
        unit: "A",
        device_class: Some("current"),
        bounds: Bounds::Manual,
    }
}
/// Manual programs 35 and 36: 5 to 900 min in 5 min steps (the map says 0 to 900).
const fn minutes(min: f64, max: f64) -> Kind {
    Kind::Number {
        min,
        max,
        step: 1.0,
        increment: 5.0,
        unit: "min",
        device_class: None,
        bounds: Bounds::Manual,
    }
}

const fn reg(reg: u16, key: &'static str, name: &'static str, kind: Kind) -> Reg {
    Reg {
        reg,
        key,
        name,
        kind,
        power: false,
    }
}

/// Every R/W register in 300..337 and 406..426 of the map, except the warning
/// flags at 108..109 (see [`is_writable`]).
pub static REGISTERS: &[Reg] = &[
    reg(300, "output_mode", "Output mode", Kind::Enum(OUTPUT_MODE)),
    reg(
        301,
        "output_priority",
        "Output priority",
        Kind::Enum(OUTPUT_PRIORITY),
    ),
    reg(
        302,
        "input_voltage_range",
        "Input voltage range",
        Kind::Enum(INPUT_RANGE),
    ),
    reg(303, "buzzer_mode", "Buzzer mode", Kind::Enum(BUZZER)),
    reg(305, "lcd_backlight", "LCD backlight", Kind::Enum(BACKLIGHT)),
    reg(
        306,
        "lcd_auto_home",
        "LCD returns to home page",
        Kind::Enum(AUTO_HOME),
    ),
    reg(
        307,
        "energy_saving",
        "Energy saving mode",
        Kind::Enum(OFF_ON),
    ),
    reg(
        308,
        "overload_restart",
        "Overload restart",
        Kind::Enum(RESTART),
    ),
    reg(
        309,
        "overtemp_restart",
        "Over temperature restart",
        Kind::Enum(RESTART),
    ),
    reg(
        310,
        "overload_bypass",
        "Overload transfer to bypass",
        Kind::Enum(DISABLE_ENABLE),
    ),
    reg(
        313,
        "eq_mode",
        "Battery equalization",
        Kind::Enum(DISABLE_ENABLE),
    ),
    reg(
        320,
        "output_voltage",
        "Output voltage setting",
        Kind::Enum(OUTPUT_VOLTAGE),
    ),
    reg(
        321,
        "output_frequency",
        "Output frequency setting",
        Kind::Enum(FREQUENCY),
    ),
    reg(
        323,
        "battery_ovp",
        "Battery overvoltage protection",
        // No LCD program. Assumed range; 66.0 V was observed on a real unit
        // (bench test 2026-12-07), so the top is 66.0 V. Must stay above the
        // bulk voltage (LINKS).
        volts(48.0, 66.0, Bounds::Assumed),
    ),
    reg(
        324,
        "max_charging_voltage",
        "Max charging voltage",
        // Program 26, p. 23: 48.0 to 62.0 V; kept at 60.0 V (LiFePO4 safe).
        volts(48.0, 60.0, Bounds::Manual),
    ),
    reg(
        325,
        "floating_voltage",
        "Floating charging voltage",
        // Program 27, p. 23: 48.0 V up to program 26.
        volts(48.0, 60.0, Bounds::Manual),
    ),
    reg(
        326,
        "discharge_recovery",
        "Battery discharge recovery (mains)",
        // Program 13 ("back to battery"), p. 21: 48 to 62 V, at most program
        // 26 - 0.4 V and above program 12.
        volts(48.0, 62.0, Bounds::Manual),
    ),
    reg(
        327,
        "low_protection_mains",
        "Battery low protection (mains)",
        // Program 12 ("back to utility"), p. 21: 44.0 to 57.2 V, below program 13.
        volts(44.0, 57.2, Bounds::Manual),
    ),
    reg(
        329,
        "low_protection_offgrid",
        "Battery low protection (off-grid)",
        // Program 29 (low DC cut-off), p. 24: 40.0 to 54.0 V, below program 12.
        volts(40.0, 54.0, Bounds::Manual),
    ),
    reg(
        331,
        "charging_priority",
        "Charging priority",
        Kind::Enum(CHARGE_PRIORITY),
    ),
    reg(
        332,
        "max_charging_current",
        "Max charging current",
        // Program 02, p. 19: 10 to 80 A. Real units hold odd values (79.0 A
        // read on the bench), so this is a 0.1 A number, not 10 A steps.
        amps(10.0, 80.0),
    ),
    reg(
        333,
        "max_mains_charging_current",
        "Max mains charging current",
        // Program 11, p. 20: 2 A, then 10 to 80 A. A 0.1 A number from 2.0 to
        // 80.0 A so off-grid values read from the unit still show.
        amps(2.0, 80.0),
    ),
    reg(
        334,
        "eq_voltage",
        "Equalization charging voltage",
        // Program 34, p. 25: 48 to 64 V.
        volts(48.0, 64.0, Bounds::Manual),
    ),
    reg(335, "eq_time", "Equalization time", minutes(5.0, 900.0)),
    reg(
        336,
        "eq_timeout",
        "Equalization timeout exit",
        minutes(5.0, 900.0),
    ),
    reg(
        337,
        "eq_interval",
        "Equalization interval",
        Kind::Number {
            // Map: 1 to 90 days (program 37, p. 25, allows 0; 0 is not used).
            min: 1.0,
            max: 90.0,
            step: 1.0,
            increment: 1.0,
            unit: "d",
            device_class: None,
            bounds: Bounds::Map,
        },
    ),
    reg(
        406,
        "turn_on_mode",
        "Turn-on mode",
        Kind::Enum(TURN_ON_MODE),
    ),
    Reg {
        reg: 420,
        key: "remote_switch",
        name: "Remote switch",
        kind: Kind::Enum(REMOTE_SWITCH),
        power: true,
    },
    reg(426, "exit_fault", "Exit fault mode", Kind::Action),
];

pub fn by_reg(r: u16) -> Option<&'static Reg> {
    REGISTERS.iter().find(|x| x.reg == r)
}

pub fn by_key(k: &str) -> Option<&'static Reg> {
    REGISTERS.iter().find(|x| x.key == k)
}

/// Registers 108..109 are marked R/W in the map, but they are the warning
/// flags the inverter itself sets. Writing them has no meaning, so they are
/// deliberately not in the table and every write to them is refused.
pub fn is_writable(r: u16) -> bool {
    by_reg(r).is_some()
}

/// Which writes the operator has allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub allow_writes: bool,
    /// Also allow registers that can cut power (420).
    pub allow_power_control: bool,
}

/// Why a write was refused before any frame was built.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    WritesDisabled,
    PowerControlDisabled,
    UnknownRegister(u16),
    Invalid(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::WritesDisabled => write!(f, "writes are disabled (set allow_writes)"),
            Refusal::PowerControlDisabled => {
                write!(f, "this register can cut power (set allow_power_control)")
            }
            Refusal::UnknownRegister(r) => write!(f, "register {r} is not a writable setting"),
            Refusal::Invalid(m) => write!(f, "{m}"),
        }
    }
}

impl Reg {
    /// The label for a raw value, or the number in engineering units.
    pub fn display(&self, raw: u16) -> String {
        match &self.kind {
            Kind::Enum(opts) => opts
                .iter()
                .find(|(v, _)| *v == raw)
                .map(|(_, n)| (*n).to_string())
                .unwrap_or_else(|| format!("unknown ({raw})")),
            Kind::Number { step, .. } => format_number(f64::from(raw) * step, *step),
            Kind::Action => raw.to_string(),
        }
    }

    /// Turn user text into the raw register value, or say why not.
    ///
    /// Enums take the label (any case) or the raw number. Numbers take the value
    /// in engineering units (`56.4` for 56.4 V) and must sit on the step and
    /// inside the bounds. Actions take `1`.
    pub fn parse(&self, text: &str) -> Result<u16, String> {
        let t = text.trim();
        match &self.kind {
            Kind::Enum(opts) => {
                if let Some((v, _)) = opts.iter().find(|(_, n)| n.eq_ignore_ascii_case(t)) {
                    return Ok(*v);
                }
                let raw: u16 = t
                    .parse()
                    .map_err(|_| format!("`{t}` is not one of: {}", labels(opts)))?;
                if opts.iter().any(|(v, _)| *v == raw) {
                    Ok(raw)
                } else {
                    Err(format!("{raw} is not allowed; allowed: {}", labels(opts)))
                }
            }
            Kind::Number {
                min,
                max,
                step,
                increment,
                unit,
                ..
            } => {
                let v: f64 = t.parse().map_err(|_| format!("`{t}` is not a number"))?;
                if !v.is_finite() {
                    return Err("value is not finite".into());
                }
                if v < *min || v > *max {
                    return Err(format!("{v} {unit} is outside {min} to {max} {unit}"));
                }
                let raw = (v / step).round();
                if (raw * step - v).abs() > step * 1e-6 {
                    return Err(format!("{v} is not a multiple of {step} {unit}"));
                }
                let k = v / increment;
                if (k - k.round()).abs() > 1e-6 {
                    return Err(format!("{v} is not a multiple of {increment} {unit}"));
                }
                if !(0.0..=f64::from(u16::MAX)).contains(&raw) {
                    return Err("value does not fit the register".into());
                }
                Ok(raw as u16)
            }
            Kind::Action => match t {
                "1" => Ok(1),
                _ => Err("only 1 is accepted".into()),
            },
        }
    }
}

fn labels(opts: &[(u16, &str)]) -> String {
    opts.iter()
        .map(|(v, n)| format!("{v}={n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_number(v: f64, step: f64) -> String {
    if step >= 1.0 {
        format!("{v:.0}")
    } else if step >= 0.1 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// Check policy and value for a write of `text` to register `r`. This is the
/// only way to get a raw value to send.
pub fn check_write(policy: Policy, r: u16, text: &str) -> Result<(&'static Reg, u16), Refusal> {
    if !policy.allow_writes {
        return Err(Refusal::WritesDisabled);
    }
    let reg = by_reg(r).ok_or(Refusal::UnknownRegister(r))?;
    if reg.power && !policy.allow_power_control {
        return Err(Refusal::PowerControlDisabled);
    }
    let raw = reg.parse(text).map_err(Refusal::Invalid)?;
    Ok((reg, raw))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rel {
    Lt,
    Le,
    Gt,
    Ge,
}

/// A rule between two settings: the new raw value of `reg` must be `rel` the
/// current raw value of `other` plus `offset` (raw units).
#[derive(Debug, PartialEq)]
pub struct Link {
    pub reg: u16,
    pub rel: Rel,
    pub other: u16,
    pub offset: i32,
    pub why: &'static str,
}

const fn link(reg: u16, rel: Rel, other: u16, offset: i32, why: &'static str) -> Link {
    Link {
        reg,
        rel,
        other,
        offset,
        why,
    }
}

/// Cross-setting rules from the manual (and one assumed: overvoltage protection
/// above bulk). Each rule is listed from both sides, so writing either register
/// checks it. Raw units are 0.1 V.
pub static LINKS: &[Link] = &[
    // Program 26 >= program 27 (p. 23).
    link(
        324,
        Rel::Ge,
        325,
        0,
        "bulk must be at least float (manual program 26)",
    ),
    link(
        325,
        Rel::Le,
        324,
        0,
        "float must be at most bulk (manual program 26)",
    ),
    // Program 13 <= program 26 - 0.4 V (p. 21).
    link(
        324,
        Rel::Ge,
        326,
        4,
        "bulk must be at least back-to-battery + 0.4 V (manual program 13)",
    ),
    link(
        326,
        Rel::Le,
        324,
        -4,
        "back-to-battery must be at most bulk - 0.4 V (manual program 13)",
    ),
    // Program 13 > program 12 (p. 21).
    link(
        326,
        Rel::Gt,
        327,
        0,
        "back-to-battery must be above back-to-utility (manual program 13)",
    ),
    link(
        327,
        Rel::Lt,
        326,
        0,
        "back-to-utility must be below back-to-battery (manual program 12)",
    ),
    // Program 29 < program 12 (p. 24).
    link(
        327,
        Rel::Gt,
        329,
        0,
        "back-to-utility must be above low DC cut-off (manual program 29)",
    ),
    link(
        329,
        Rel::Lt,
        327,
        0,
        "low DC cut-off must be below back-to-utility (manual program 29)",
    ),
    // Assumed: overvoltage protection above the bulk voltage, or charging faults.
    link(
        323,
        Rel::Gt,
        324,
        0,
        "overvoltage protection must be above bulk (assumed)",
    ),
    link(
        324,
        Rel::Lt,
        323,
        0,
        "bulk must be below overvoltage protection (assumed)",
    ),
];

impl Link {
    /// Does `raw` (the new value of `reg`) satisfy the rule, given `other`'s value?
    pub fn holds(&self, raw: u16, other: u16) -> bool {
        let a = i32::from(raw);
        let b = i32::from(other) + self.offset;
        match self.rel {
            Rel::Lt => a < b,
            Rel::Le => a <= b,
            Rel::Gt => a > b,
            Rel::Ge => a >= b,
        }
    }
}

/// Check the [`LINKS`] rules for writing `raw` to `r`, reading the related
/// registers from the inverter. A related register that cannot be read refuses
/// the write (it cannot be checked).
pub fn check_links<T: Transport>(client: &mut Client<T>, r: u16, raw: u16) -> Result<(), Refusal> {
    for l in LINKS.iter().filter(|l| l.reg == r) {
        let other = client
            .read_holding(l.other, 1)
            .ok()
            .and_then(|v| v.first().copied())
            .ok_or_else(|| {
                Refusal::Invalid(format!(
                    "cannot read register {} to check: {}",
                    l.other, l.why
                ))
            })?;
        if !l.holds(raw, other) {
            return Err(Refusal::Invalid(format!(
                "{} (register {} is {other} raw, new value {raw} raw)",
                l.why, l.other
            )));
        }
    }
    Ok(())
}

/// The result of a write that went out.
#[derive(Debug, PartialEq)]
pub enum WriteOutcome {
    /// Written and the read-back matched.
    Ok { old: Option<u16>, new: u16 },
    /// Written but the read-back differs (or could not be read).
    Mismatch {
        old: Option<u16>,
        wrote: u16,
        read_back: Option<u16>,
    },
}

#[derive(Debug, PartialEq)]
pub enum WriteError {
    Refused(Refusal),
    /// The frame failed on the line (nothing may have been written).
    Line(String),
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Refused(r) => write!(f, "refused: {r}"),
            WriteError::Line(m) => write!(f, "write failed: {m}"),
        }
    }
}

/// Validate, read the old value, write, read back and compare. One log line per
/// write goes to `log` (register, old, new, source, result); no device
/// identifiers are in it. The client must have `allow_writes` set too.
pub fn perform_write<T: Transport>(
    client: &mut Client<T>,
    policy: Policy,
    device: &str,
    r: u16,
    text: &str,
    source: &str,
    log: &mut dyn FnMut(String),
) -> Result<WriteOutcome, WriteError> {
    perform_write_by(client, policy, device, r, text, source, None, log)
}

/// [`perform_write`], refused when `not_after` has passed by the time the
/// checks and the old-value read are done.
#[allow(clippy::too_many_arguments)]
pub fn perform_write_by<T: Transport>(
    client: &mut Client<T>,
    policy: Policy,
    device: &str,
    r: u16,
    text: &str,
    source: &str,
    not_after: Option<Instant>,
    log: &mut dyn FnMut(String),
) -> Result<WriteOutcome, WriteError> {
    let checked = check_write(policy, r, text)
        .and_then(|(reg, raw)| check_links(client, r, raw).map(|()| (reg, raw)));
    let (reg, raw) = match checked {
        Ok(x) => x,
        Err(e) => {
            log(format!(
                "write refused device={device} reg={r} value={text:?} source={source}: {e}"
            ));
            return Err(WriteError::Refused(e));
        }
    };
    // Action registers (426) are write-only triggers: no old value, no read-back.
    let readable = !matches!(reg.kind, Kind::Action);
    let old = if readable {
        client
            .read_holding(r, 1)
            .ok()
            .and_then(|v| v.first().copied())
    } else {
        None
    };
    if not_after.is_some_and(|t| Instant::now() > t) {
        let e = Refusal::Invalid("stale, the command got too old while the line was read".into());
        log(format!(
            "write refused device={device} reg={r} value={text:?} source={source}: {e}"
        ));
        return Err(WriteError::Refused(e));
    }
    if let Err(e) = client.write_register_by(r, raw, not_after) {
        // Once a frame may have landed, only the inverter knows the result: it
        // is read back below, never sent again. A trigger has nothing to read.
        let landed = client.write_may_have_landed();
        let what = if landed { "result UNKNOWN" } else { "failed" };
        log(format!(
            "write {what} device={device} reg={r} old={old:?} new={raw} source={source}: {e}"
        ));
        if !landed || !readable {
            return Err(WriteError::Line(e.to_string()));
        }
    }
    if !readable {
        log(format!(
            "write ok device={device} reg={r} old=n/a new={raw} source={source} (no read-back for a trigger)"
        ));
        return Ok(WriteOutcome::Ok {
            old: None,
            new: raw,
        });
    }
    let read_back = client
        .read_holding(r, 1)
        .ok()
        .and_then(|v| v.first().copied());
    if read_back == Some(raw) {
        log(format!(
            "write ok device={device} reg={r} old={old:?} new={raw} source={source}"
        ));
        Ok(WriteOutcome::Ok { old, new: raw })
    } else {
        log(format!(
            "write MISMATCH device={device} reg={r} old={old:?} wrote={raw} read_back={read_back:?} source={source}"
        ));
        Ok(WriteOutcome::Mismatch {
            old,
            wrote: raw,
            read_back,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modbus::mock::{Mock, reply};
    use crate::modbus::{ClientOptions, build_write_single};
    use std::time::Duration;

    const ON: Policy = Policy {
        allow_writes: true,
        allow_power_control: false,
    };

    fn opts() -> ClientOptions {
        ClientOptions {
            allow_writes: true,
            backoff: Duration::from_millis(1),
            timeout: Duration::from_millis(50),
            attempts: 1,
            ..ClientOptions::default()
        }
    }

    #[test]
    fn table_is_sane() {
        let mut seen = std::collections::HashSet::new();
        for r in REGISTERS {
            assert!(seen.insert(r.reg), "duplicate register {}", r.reg);
            assert!(by_key(r.key).is_some());
            match &r.kind {
                Kind::Enum(o) => assert!(!o.is_empty()),
                Kind::Number {
                    min,
                    max,
                    step,
                    increment,
                    ..
                } => {
                    assert!(min <= max && *step > 0.0);
                    assert!(*max / step <= f64::from(u16::MAX));
                    let k = increment / step;
                    assert!((k - k.round()).abs() < 1e-9 && k >= 1.0);
                }
                Kind::Action => {}
            }
        }
        // 420 is the only register behind allow_power_control.
        let power: Vec<u16> = REGISTERS
            .iter()
            .filter(|r| r.power)
            .map(|r| r.reg)
            .collect();
        assert_eq!(power, vec![420]);
        // The map's R/W registers are all present, and 108..109 deliberately are not.
        for r in [
            300, 301, 302, 303, 305, 306, 307, 308, 309, 310, 313, 320, 321, 323, 324, 325, 326,
            327, 329, 331, 332, 333, 334, 335, 336, 337, 406, 420, 426,
        ] {
            assert!(is_writable(r), "{r}");
        }
        assert!(!is_writable(108) && !is_writable(109) && !is_writable(215));
    }

    #[test]
    fn map_and_manual_ranges() {
        // Programs 35/36: 5 to 900 min in 5 min steps.
        assert!(check_write(ON, 335, "0").is_err());
        assert_eq!(check_write(ON, 335, "5").unwrap().1, 5);
        assert_eq!(check_write(ON, 335, "900").unwrap().1, 900);
        assert!(check_write(ON, 335, "901").is_err());
        assert!(check_write(ON, 335, "-1").is_err());
        assert!(check_write(ON, 335, "1.5").is_err());
        assert!(check_write(ON, 335, "62").is_err());
        assert!(check_write(ON, 336, "0").is_err());
        assert_eq!(check_write(ON, 336, "900").unwrap().1, 900);
        assert!(check_write(ON, 336, "901").is_err());
        assert_eq!(check_write(ON, 337, "1").unwrap().1, 1);
        assert_eq!(check_write(ON, 337, "90").unwrap().1, 90);
        assert!(check_write(ON, 337, "0").is_err());
        assert!(check_write(ON, 337, "91").is_err());
    }

    #[test]
    fn enums_accept_only_listed_values() {
        assert_eq!(check_write(ON, 301, "2").unwrap().1, 2);
        assert_eq!(check_write(ON, 301, "pv-battery-utility").unwrap().1, 2);
        assert!(check_write(ON, 301, "3").is_err());
        assert!(check_write(ON, 301, "banana").is_err());
        assert!(check_write(ON, 331, "4").is_err());
        assert_eq!(check_write(ON, 321, "60 Hz").unwrap().1, 6000);
        assert_eq!(check_write(ON, 321, "5000").unwrap().1, 5000);
        assert!(check_write(ON, 321, "5500").is_err());
        assert!(check_write(ON, 406, "3").is_err());
    }

    #[test]
    fn numbers_scale_and_bound() {
        assert_eq!(check_write(ON, 324, "56.4").unwrap().1, 564);
        assert_eq!(check_write(ON, 332, "60").unwrap().1, 600);
        assert!(check_write(ON, 324, "70").is_err());
        assert!(check_write(ON, 324, "30").is_err());
        assert!(check_write(ON, 324, "56.45").is_err());
        assert!(check_write(ON, 324, "NaN").is_err());
        assert!(check_write(ON, 324, "inf").is_err());
        assert!(check_write(ON, 332, "1000").is_err());
        assert_eq!(check_write(ON, 320, "120 V").unwrap().1, 1200);
        assert!(check_write(ON, 320, "118").is_err());
        assert!(check_write(ON, 320, "1180").is_err());
    }

    #[test]
    fn manual_bounds() {
        // Program 26/27/34: from 48 V.
        for r in [324, 325, 334, 326] {
            assert!(check_write(ON, r, "47.9").is_err(), "{r}");
            assert!(check_write(ON, r, "48").is_ok(), "{r}");
        }
        assert!(check_write(ON, 324, "60.1").is_err());
        assert!(check_write(ON, 334, "64.1").is_err());
        assert!(check_write(ON, 326, "62.1").is_err());
        // Program 12: 44.0 to 57.2 V.
        assert!(check_write(ON, 327, "43.9").is_err());
        assert!(check_write(ON, 327, "57.3").is_err());
        assert!(check_write(ON, 327, "57.2").is_ok());
        // Program 29: 40.0 to 54.0 V.
        assert!(check_write(ON, 329, "54.1").is_err());
        assert!(check_write(ON, 329, "40").is_ok());
        // 323: assumed 48.0 to 66.0 V (66.0 V seen on a real unit).
        assert_eq!(check_write(ON, 323, "66").unwrap().1, 660);
        assert!(check_write(ON, 323, "66.1").is_err());
        assert!(check_write(ON, 323, "47.9").is_err());
        // Program 02: 10.0 to 80.0 A in 0.1 A; program 11 adds 2.0 A.
        assert_eq!(check_write(ON, 332, "60").unwrap().1, 600);
        assert_eq!(check_write(ON, 332, "79").unwrap().1, 790);
        assert!(check_write(ON, 332, "80.1").is_err());
        assert!(check_write(ON, 332, "9.9").is_err());
        assert!(check_write(ON, 332, "2").is_err());
        assert_eq!(check_write(ON, 333, "2").unwrap().1, 20);
        assert_eq!(check_write(ON, 333, "79.5").unwrap().1, 795);
        assert!(check_write(ON, 333, "90").is_err());
    }

    #[test]
    fn links_hold_both_ways() {
        let l = |r: u16, o: u16| LINKS.iter().find(|l| l.reg == r && l.other == o).unwrap();
        assert!(l(324, 325).holds(564, 540));
        assert!(!l(324, 325).holds(530, 540));
        assert!(l(325, 324).holds(564, 564));
        assert!(!l(326, 324).holds(562, 564));
        assert!(l(326, 324).holds(560, 564));
        assert!(!l(327, 326).holds(520, 520));
        assert!(!l(329, 327).holds(460, 460));
        assert!(!l(323, 324).holds(564, 564));
        // Every rule has its mirror.
        for a in LINKS {
            assert!(
                LINKS.iter().any(|b| b.reg == a.other && b.other == a.reg),
                "{a:?}"
            );
        }
    }

    #[test]
    fn linked_write_reads_the_other_register_first() {
        // Float 55.0 V while bulk reads 54.0 V: refused, nothing written.
        let mut c = Client::new(Mock::new(vec![reply(1, 3, &[540])]), opts());
        let out = perform_write(&mut c, ON, "inv", 325, "55", "cli", &mut |_| {});
        assert!(matches!(out, Err(WriteError::Refused(Refusal::Invalid(_)))));
        let w = c.into_transport().written;
        assert_eq!(w.len(), 1);
        assert_eq!(w[0][1], 3);
        // Unreadable related register: refused too.
        let mut c = Client::new(Mock::new(vec![]), opts());
        let out = perform_write(&mut c, ON, "inv", 325, "54", "cli", &mut |_| {});
        assert!(matches!(out, Err(WriteError::Refused(_))));
        assert!(c.into_transport().written.iter().all(|w| w[1] == 3));
        // Float 54.0 V under bulk 56.4 V: read bulk, old, write, read back.
        let mock = Mock::new(vec![
            reply(1, 3, &[564]),
            reply(1, 3, &[540]),
            echo(325, 540),
            reply(1, 3, &[540]),
        ]);
        let mut c = Client::new(mock, opts());
        let out = perform_write(&mut c, ON, "inv", 325, "54", "cli", &mut |_| {});
        assert_eq!(
            out,
            Ok(WriteOutcome::Ok {
                old: Some(540),
                new: 540
            })
        );
    }

    #[test]
    fn unknown_and_trigger_registers() {
        assert_eq!(
            check_write(ON, 108, "0"),
            Err(Refusal::UnknownRegister(108))
        );
        assert_eq!(
            check_write(ON, 215, "0"),
            Err(Refusal::UnknownRegister(215))
        );
        assert_eq!(check_write(ON, 426, "1").unwrap().1, 1);
        assert!(check_write(ON, 426, "0").is_err());
    }

    #[test]
    fn policy_gates() {
        let off = Policy::default();
        assert_eq!(check_write(off, 335, "10"), Err(Refusal::WritesDisabled));
        assert_eq!(
            check_write(ON, 420, "0"),
            Err(Refusal::PowerControlDisabled)
        );
        let pc = Policy {
            allow_writes: true,
            allow_power_control: true,
        };
        assert_eq!(check_write(pc, 420, "Remote shutdown").unwrap().1, 0);
        // allow_power_control alone does nothing.
        let only_pc = Policy {
            allow_writes: false,
            allow_power_control: true,
        };
        assert_eq!(check_write(only_pc, 420, "0"), Err(Refusal::WritesDisabled));
    }

    fn echo(reg: u16, v: u16) -> Vec<u8> {
        build_write_single(1, reg, v, true).unwrap().to_vec()
    }

    #[test]
    fn write_with_good_readback() {
        let mock = Mock::new(vec![
            reply(1, 3, &[300]),
            echo(335, 600),
            reply(1, 3, &[600]),
        ]);
        let mut c = Client::new(mock, opts());
        let mut lines = Vec::new();
        let out = perform_write(&mut c, ON, "inv", 335, "600", "test", &mut |l| {
            lines.push(l)
        });
        assert_eq!(
            out,
            Ok(WriteOutcome::Ok {
                old: Some(300),
                new: 600
            })
        );
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("reg=335")
                && lines[0].contains("old=Some(300)")
                && lines[0].contains("new=600")
        );
        assert!(lines[0].contains("source=test"));
        let w = c.into_transport().written;
        assert_eq!(w.len(), 3);
        assert_eq!(w[1], echo(335, 600));
    }

    #[test]
    fn write_with_readback_mismatch_is_reported() {
        let mock = Mock::new(vec![
            reply(1, 3, &[300]),
            echo(335, 600),
            reply(1, 3, &[300]),
        ]);
        let mut c = Client::new(mock, opts());
        let mut lines = Vec::new();
        let out = perform_write(&mut c, ON, "inv", 335, "600", "mqtt", &mut |l| {
            lines.push(l)
        });
        assert_eq!(
            out,
            Ok(WriteOutcome::Mismatch {
                old: Some(300),
                wrote: 600,
                read_back: Some(300)
            })
        );
        assert!(lines[0].contains("MISMATCH"));
    }

    #[test]
    fn readback_that_cannot_be_read_is_a_mismatch() {
        let mock = Mock::new(vec![reply(1, 3, &[300]), echo(335, 600)]);
        let mut c = Client::new(mock, opts());
        let out = perform_write(&mut c, ON, "inv", 335, "600", "cli", &mut |_| {});
        assert!(matches!(
            out,
            Ok(WriteOutcome::Mismatch {
                read_back: None,
                ..
            })
        ));
    }

    #[test]
    fn refused_writes_send_nothing() {
        let mut c = Client::new(Mock::new(vec![]), opts());
        let mut lines = Vec::new();
        let out = perform_write(&mut c, ON, "inv", 335, "901", "cli", &mut |l| lines.push(l));
        assert!(matches!(out, Err(WriteError::Refused(Refusal::Invalid(_)))));
        let out = perform_write(
            &mut c,
            Policy::default(),
            "inv",
            335,
            "5",
            "cli",
            &mut |l| lines.push(l),
        );
        assert_eq!(out, Err(WriteError::Refused(Refusal::WritesDisabled)));
        assert_eq!(lines.len(), 2);
        assert!(c.into_transport().written.is_empty());
    }

    /// The reply that refuses a function 06 write.
    fn refusal() -> Vec<u8> {
        exception(3)
    }

    fn exception(code: u8) -> Vec<u8> {
        let mut f = vec![1, 0x86, code];
        let crc = crate::crc::crc16(&f);
        f.extend_from_slice(&crc.to_le_bytes());
        f
    }

    #[test]
    fn line_failure_is_an_error_not_a_panic() {
        // The line dies after the old value: the write may have landed, and
        // the read-back fails too. It is reported, never as written.
        let mock = Mock::new(vec![reply(1, 3, &[300])]);
        let mut c = Client::new(mock, opts());
        let mut lines = Vec::new();
        let out = perform_write(&mut c, ON, "inv", 335, "600", "cli", &mut |l| lines.push(l));
        assert_eq!(
            out,
            Ok(WriteOutcome::Mismatch {
                old: Some(300),
                wrote: 600,
                read_back: None
            })
        );
        assert!(lines[0].contains("result UNKNOWN"), "{lines:?}");
        assert!(lines[1].contains("MISMATCH"), "{lines:?}");
        assert_eq!(c.into_transport().written.len(), 3);
        // Refused on the first try: it failed, and nothing is read back.
        let mock = Mock::new(vec![reply(1, 3, &[300]), refusal()]);
        let mut c = Client::new(mock, opts());
        let mut lines = Vec::new();
        let out = perform_write(&mut c, ON, "inv", 335, "600", "cli", &mut |l| lines.push(l));
        assert!(matches!(out, Err(WriteError::Line(_))));
        assert!(lines[0].starts_with("write failed"), "{lines:?}");
        assert_eq!(c.into_transport().written.len(), 2);
    }

    #[test]
    fn only_exceptions_1_to_3_say_that_nothing_was_written() {
        for code in [1, 2, 3, 4, 5] {
            let mut replies = vec![reply(1, 3, &[300]), exception(code)];
            replies.push(reply(1, 3, &[600]));
            let mut c = Client::new(Mock::new(replies), opts());
            let mut lines = Vec::new();
            let out = perform_write(&mut c, ON, "inv", 335, "600", "cli", &mut |l| lines.push(l));
            let sent = c.into_transport().written;
            assert_eq!(sent.iter().filter(|f| f[1] == 6).count(), 1, "{code}");
            if code <= 3 {
                assert!(matches!(out, Err(WriteError::Line(_))), "{code}");
                assert!(lines[0].starts_with("write failed"), "{lines:?}");
                assert_eq!(sent.len(), 2, "{code}");
            } else {
                assert!(matches!(out, Ok(WriteOutcome::Ok { .. })), "{code}");
                assert!(lines[0].contains("result UNKNOWN"), "{lines:?}");
                assert_eq!(sent.len(), 3, "{code}");
            }
        }
    }

    #[test]
    fn a_write_whose_replies_were_all_lost_is_read_back() {
        // All three tries unanswered, or a refusal of a retry: either way the
        // first frame may have landed.
        for (replies, writes) in [
            (vec![vec![], vec![], vec![]], 3),
            (vec![vec![], refusal()], 2),
        ] {
            let mut all = vec![reply(1, 3, &[300])];
            all.extend(replies);
            all.push(reply(1, 3, &[600]));
            let opts = ClientOptions {
                attempts: 3,
                ..opts()
            };
            let mut c = Client::new(Mock::new(all), opts);
            let mut lines = Vec::new();
            let out = perform_write(&mut c, ON, "inv", 335, "600", "mqtt", &mut |l| {
                lines.push(l)
            });
            assert_eq!(
                out,
                Ok(WriteOutcome::Ok {
                    old: Some(300),
                    new: 600
                })
            );
            assert!(lines[0].contains("result UNKNOWN"), "{lines:?}");
            let w = c.into_transport().written;
            assert_eq!(w.iter().filter(|f| f[1] == 6).count(), writes);
            assert_eq!(w.len(), writes + 2, "old value, writes, one read-back");
        }
    }

    #[test]
    fn a_lost_write_reply_past_the_deadline_is_read_back_not_resent() {
        // Old value, no reply to the write, then the read-back.
        let mock = Mock::new(vec![reply(1, 3, &[300]), vec![], reply(1, 3, &[600])]);
        let mut c = Client::new(
            mock,
            ClientOptions {
                attempts: 3,
                backoff: Duration::from_millis(300),
                ..opts()
            },
        );
        let mut lines = Vec::new();
        let out = perform_write_by(
            &mut c,
            ON,
            "inv",
            335,
            "600",
            "mqtt",
            Some(Instant::now() + Duration::from_millis(200)),
            &mut |l| lines.push(l),
        );
        assert_eq!(
            out,
            Ok(WriteOutcome::Ok {
                old: Some(300),
                new: 600
            })
        );
        assert!(lines[0].contains("result UNKNOWN"), "{lines:?}");
        let w = c.into_transport().written;
        assert_eq!(w.len(), 3, "read, one write, read back");
        assert_eq!(w.iter().filter(|f| f[1] == 6).count(), 1);
    }

    #[test]
    fn trigger_has_no_readback() {
        let mock = Mock::new(vec![echo(426, 1)]);
        let mut c = Client::new(mock, opts());
        let out = perform_write(&mut c, ON, "inv", 426, "1", "cli", &mut |_| {});
        assert_eq!(out, Ok(WriteOutcome::Ok { old: None, new: 1 }));
        assert_eq!(c.into_transport().written.len(), 1);
    }

    #[test]
    fn display() {
        assert_eq!(by_reg(321).unwrap().display(6000), "60 Hz");
        assert_eq!(by_reg(324).unwrap().display(564), "56.4");
        assert_eq!(by_reg(332).unwrap().display(600), "60.0");
        assert_eq!(by_reg(335).unwrap().display(30), "30");
        assert_eq!(by_reg(301).unwrap().display(9), "unknown (9)");
    }

    #[test]
    fn real_bench_values_decode_and_display() {
        // Read from two EG4 3000EHV-48 units on 2026-12-07. A value read from
        // the inverter always decodes, even outside the write bounds.
        let max_charge = by_reg(332).unwrap();
        assert_eq!(max_charge.display(790), "79.0");
        assert!(!max_charge.display(790).contains("unknown"));
        let ovp = by_reg(323).unwrap();
        assert_eq!(ovp.display(660), "66.0");
        assert!(!ovp.display(660).contains("unknown"));
        // 333 read "20 A" (raw 200).
        assert_eq!(by_reg(333).unwrap().display(200), "20.0");
        // 302 reads 2; the map lists only 0 and 1.
        assert_eq!(by_reg(302).unwrap().display(2), "unknown (2)");
        // Out-of-bounds numbers still display (bounds are for writes only).
        assert_eq!(by_reg(332).unwrap().display(1), "0.1");
        assert_eq!(by_reg(323).unwrap().display(u16::MAX), "6553.5");
        // Every register displays every raw value without panicking.
        for r in REGISTERS {
            for raw in [0, 1, 2, 790, 660, u16::MAX] {
                assert!(!r.display(raw).is_empty());
            }
        }
    }

    #[test]
    fn unknown_current_value_never_blocks_a_known_write() {
        // 302 reads 2 (not in the map): writing a known value still goes out.
        let mock = Mock::new(vec![reply(1, 3, &[2]), echo(302, 0), reply(1, 3, &[0])]);
        let mut c = Client::new(mock, opts());
        let out = perform_write(&mut c, ON, "inv", 302, "Wide range", "cli", &mut |_| {});
        assert_eq!(
            out,
            Ok(WriteOutcome::Ok {
                old: Some(2),
                new: 0
            })
        );
        // 332 holds 79.0 A (off the 10 A grid): writing 60 A is not blocked.
        let mock = Mock::new(vec![
            reply(1, 3, &[790]),
            echo(332, 600),
            reply(1, 3, &[600]),
        ]);
        let mut c = Client::new(mock, opts());
        let out = perform_write(&mut c, ON, "inv", 332, "60", "cli", &mut |_| {});
        assert_eq!(
            out,
            Ok(WriteOutcome::Ok {
                old: Some(790),
                new: 600
            })
        );
        // 323 at 66.0 V is above bulk (56.4 V), so the link rule holds for it.
        assert!(
            LINKS
                .iter()
                .any(|l| l.reg == 323 && l.other == 324 && l.holds(660, 564))
        );
    }
}
