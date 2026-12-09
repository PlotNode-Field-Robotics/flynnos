//! What is published: every sensor and binary sensor as a table row that says
//! where its value comes from, plus the state JSON built from those rows.
//! Control state rows live in `controls`.

use crate::controls::{CONTROLS, Control};
use crate::layout::{Block, Val};
use crate::snapshot::{Pack, Snapshot};
use serde_json::{Map, Value, json};

/// How a decoded value becomes the published one.
#[derive(Clone, Copy, Debug)]
pub enum Conv {
    Id,
    /// Minutes; the unit's "nothing to report" value (8639940) becomes null.
    Minutes,
    /// true when not zero.
    Nz,
    /// true when zero.
    Zero,
    /// true when bit 7 is set.
    Bit7,
    /// the low 7 bits.
    Low7,
    /// raw / n.
    Div(f64),
    /// number to text; unknown numbers become null.
    Label(&'static [(&'static str, i64)]),
}

pub fn convert(v: &Val, c: Conv) -> Value {
    let Some(i) = v.as_f64() else {
        return v.to_json();
    };
    match c {
        Conv::Id => v.to_json(),
        Conv::Minutes => {
            if i as i64 >= 8_639_940 || i < 0.0 {
                Value::Null
            } else {
                v.to_json()
            }
        }
        Conv::Nz => json!(i != 0.0),
        Conv::Zero => json!(i == 0.0),
        Conv::Bit7 => json!((i as i64) & 0x80 != 0),
        Conv::Low7 => json!((i as i64) & 0x7f),
        Conv::Div(d) => json!(i / d),
        Conv::Label(l) => l
            .iter()
            .find(|(_, n)| *n == i as i64)
            .map_or(Value::Null, |(s, _)| json!(s)),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Sensor {
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub dc: &'static str,
    pub sc: &'static str,
    pub from: &'static str,
    pub conv: Conv,
    /// Created disabled in Home Assistant.
    pub hidden: bool,
    /// Diagnostic category.
    pub diag: bool,
    pub icon: &'static str,
}

const fn m(
    key: &'static str,
    name: &'static str,
    unit: &'static str,
    dc: &'static str,
    from: &'static str,
) -> Sensor {
    Sensor {
        key,
        name,
        unit,
        dc,
        sc: "measurement",
        from,
        conv: Conv::Id,
        hidden: false,
        diag: false,
        icon: "",
    }
}
/// Lifetime energy counter in Wh.
const fn en(key: &'static str, name: &'static str, from: &'static str) -> Sensor {
    Sensor {
        sc: "total_increasing",
        ..m(key, name, "Wh", "energy", from)
    }
}
/// Plain text or number with no state class.
const fn tx(
    key: &'static str,
    name: &'static str,
    unit: &'static str,
    from: &'static str,
) -> Sensor {
    Sensor {
        sc: "",
        diag: true,
        ..m(key, name, unit, "", from)
    }
}
const fn hid(s: Sensor) -> Sensor {
    Sensor {
        hidden: true,
        diag: true,
        ..s
    }
}
const fn dg(s: Sensor) -> Sensor {
    Sensor { diag: true, ..s }
}
const fn mins(s: Sensor) -> Sensor {
    Sensor {
        conv: Conv::Minutes,
        unit: "min",
        dc: "duration",
        ..s
    }
}
const fn secs(s: Sensor) -> Sensor {
    Sensor {
        unit: "s",
        dc: "duration",
        ..hid(s)
    }
}

pub const SENSORS: &[Sensor] = &[
    m(
        "battery_level",
        "Battery level",
        "%",
        "battery",
        "calc_battery_level",
    ),
    m("input_power", "Total input power", "W", "power", "pd_in_w"),
    m(
        "output_power",
        "Total output power",
        "W",
        "power",
        "pd_out_w",
    ),
    m(
        "battery_power",
        "Battery power",
        "W",
        "power",
        "calc_battery_power",
    ),
    mins(m(
        "remain_display",
        "Remaining time",
        "",
        "",
        "pd_remain_min",
    )),
    mins(m(
        "remain_charge",
        "Time to full",
        "",
        "",
        "ems_chg_remain_min",
    )),
    mins(m(
        "remain_discharge",
        "Time to empty",
        "",
        "",
        "ems_dsg_remain_min",
    )),
    m("ac_out_power", "AC output power", "W", "power", "inv_out_w"),
    dg(m(
        "ac_out_voltage",
        "AC output voltage",
        "V",
        "voltage",
        "inv_out_v",
    )),
    dg(m(
        "ac_out_current",
        "AC output current",
        "A",
        "current",
        "inv_out_a",
    )),
    dg(m(
        "ac_out_frequency",
        "AC output frequency",
        "Hz",
        "frequency",
        "inv_out_hz",
    )),
    m("ac_in_power", "AC input power", "W", "power", "inv_in_w"),
    dg(m(
        "ac_in_voltage",
        "AC input voltage",
        "V",
        "voltage",
        "inv_acin_v",
    )),
    dg(m(
        "ac_in_current",
        "AC input current",
        "A",
        "current",
        "inv_acin_a",
    )),
    dg(m(
        "ac_in_frequency",
        "AC input frequency",
        "Hz",
        "frequency",
        "inv_acin_hz",
    )),
    dg(m(
        "inverter_temperature",
        "Inverter temperature",
        "\u{b0}C",
        "temperature",
        "inv_out_temp",
    )),
    hid(m(
        "inverter_dc_temperature",
        "Inverter DC temperature",
        "\u{b0}C",
        "temperature",
        "inv_dcin_temp",
    )),
    hid(m(
        "inverter_dc_voltage",
        "Inverter DC voltage",
        "V",
        "voltage",
        "inv_dcin_v",
    )),
    hid(m(
        "inverter_dc_current",
        "Inverter DC current",
        "A",
        "current",
        "inv_dcin_a",
    )),
    hid(m(
        "ac_charge_rated_power",
        "AC charge rated power",
        "W",
        "power",
        "inv_chg_rated_w",
    )),
    hid(m(
        "ac_fast_charge_power",
        "AC fast charge power",
        "W",
        "power",
        "inv_fast_w",
    )),
    m(
        "dc_input_power",
        "DC input power (solar or car)",
        "W",
        "power",
        "mppt_in_w",
    ),
    dg(m(
        "dc_input_voltage",
        "DC input voltage",
        "V",
        "voltage",
        "mppt_in_v",
    )),
    dg(m(
        "dc_input_current",
        "DC input current",
        "A",
        "current",
        "mppt_in_a",
    )),
    dg(m(
        "mppt_temperature",
        "DC input temperature",
        "\u{b0}C",
        "temperature",
        "mppt_temp",
    )),
    hid(m(
        "mppt_output_power",
        "MPPT output power",
        "W",
        "power",
        "mppt_out_w",
    )),
    hid(m(
        "mppt_output_voltage",
        "MPPT output voltage",
        "V",
        "voltage",
        "mppt_out_v",
    )),
    hid(m(
        "mppt_output_current",
        "MPPT output current",
        "A",
        "current",
        "mppt_out_a",
    )),
    m(
        "dc12_output_power",
        "12 V car output power",
        "W",
        "power",
        "mppt_car_w",
    ),
    hid(m(
        "dc12_output_voltage",
        "12 V car output voltage",
        "V",
        "voltage",
        "mppt_car_v",
    )),
    hid(m(
        "dc12_output_current",
        "12 V car output current",
        "A",
        "current",
        "mppt_car_a",
    )),
    dg(m(
        "dc12_temperature",
        "12 V car output temperature",
        "\u{b0}C",
        "temperature",
        "mppt_car_temp",
    )),
    m(
        "anderson_output_power",
        "Anderson output power",
        "W",
        "power",
        "mppt_a12_w",
    ),
    hid(m(
        "anderson_output_voltage",
        "Anderson output voltage",
        "V",
        "voltage",
        "mppt_a12_v",
    )),
    hid(m(
        "anderson_output_current",
        "Anderson output current",
        "A",
        "current",
        "mppt_a12_a",
    )),
    dg(m(
        "dc24_temperature",
        "24 V output temperature",
        "\u{b0}C",
        "temperature",
        "mppt_dc24_temp",
    )),
    m("usb_a1_power", "USB-A 1 power", "W", "power", "pd_usb1_w"),
    m("usb_a2_power", "USB-A 2 power", "W", "power", "pd_usb2_w"),
    m(
        "usb_fast1_power",
        "USB-A fast 1 power",
        "W",
        "power",
        "pd_qc1_w",
    ),
    m(
        "usb_fast2_power",
        "USB-A fast 2 power",
        "W",
        "power",
        "pd_qc2_w",
    ),
    m("usbc1_power", "USB-C 1 power", "W", "power", "pd_typec1_w"),
    m("usbc2_power", "USB-C 2 power", "W", "power", "pd_typec2_w"),
    dg(m(
        "usbc1_temperature",
        "USB-C 1 temperature",
        "\u{b0}C",
        "temperature",
        "pd_typec1_temp",
    )),
    dg(m(
        "usbc2_temperature",
        "USB-C 2 temperature",
        "\u{b0}C",
        "temperature",
        "pd_typec2_temp",
    )),
    en("energy_ac_in", "AC input energy", "pd_e_ac_in"),
    en(
        "energy_mppt_in",
        "Solar (MPPT) input energy",
        "pd_e_mppt_in",
    ),
    en("energy_car_in", "Car input energy", "pd_e_car_in"),
    en("energy_ac_out", "AC output energy", "pd_e_ac_out"),
    en("energy_dc_out", "DC output energy", "pd_e_car_out"),
    secs(m("time_usb", "USB-A time in use", "", "", "pd_t_usb")),
    secs(m(
        "time_usb_fast",
        "USB-A fast time in use",
        "",
        "",
        "pd_t_usbqc",
    )),
    secs(m("time_usbc", "USB-C time in use", "", "", "pd_t_typec")),
    secs(m(
        "time_dc_out",
        "DC output time in use",
        "",
        "",
        "pd_t_car_out",
    )),
    secs(m(
        "time_ac_out",
        "AC output time in use",
        "",
        "",
        "pd_t_ac_out",
    )),
    secs(m(
        "time_car_in",
        "Car input time in use",
        "",
        "",
        "pd_t_car_in",
    )),
    secs(m(
        "time_mppt_in",
        "Solar input time in use",
        "",
        "",
        "pd_t_mppt",
    )),
    hid(m(
        "ems_charge_voltage",
        "EMS charge voltage request",
        "V",
        "voltage",
        "ems_chg_vol",
    )),
    hid(m(
        "ems_charge_current",
        "EMS charge current request",
        "A",
        "current",
        "ems_chg_amp",
    )),
    hid(m(
        "pack_voltage_min",
        "Parallel voltage minimum",
        "V",
        "voltage",
        "ems_vmin",
    )),
    hid(m(
        "pack_voltage_max",
        "Parallel voltage maximum",
        "V",
        "voltage",
        "ems_vmax",
    )),
    hid(m("fan_state", "Fan level", "", "", "inv_fan")),
    hid(m("ems_fan_level", "EMS fan level", "", "", "ems_fan")),
    hid(m(
        "wifi_rssi",
        "Wi-Fi signal (as reported)",
        "",
        "",
        "pd_wifi_rssi",
    )),
    hid(m(
        "relay_switch_count",
        "Relay switch count",
        "",
        "",
        "pd_relay_count",
    )),
    hid(tx("firmware_pd", "Firmware PD", "", "pd_ver")),
    hid(tx("firmware_wifi", "Firmware Wi-Fi", "", "pd_wifi_ver")),
    hid(tx("firmware_inverter", "Firmware inverter", "", "inv_ver")),
    hid(tx("firmware_mppt", "Firmware MPPT", "", "mppt_ver")),
    hid(m("error_pd", "Error code PD", "", "", "pd_err")),
    hid(m(
        "error_inverter",
        "Error code inverter",
        "",
        "",
        "inv_err",
    )),
    hid(m("error_mppt", "Error code MPPT", "", "", "mppt_fault")),
    hid(m(
        "error_ems_warning",
        "EMS warning state",
        "",
        "",
        "ems_warn",
    )),
];

#[derive(Clone, Copy, Debug)]
pub struct Binary {
    pub key: &'static str,
    pub name: &'static str,
    pub dc: &'static str,
    pub from: &'static str,
    pub conv: Conv,
    pub diag: bool,
}

pub const BINARIES: &[Binary] = &[
    Binary {
        key: "charging",
        name: "Charging",
        dc: "battery_charging",
        from: "calc_charging",
        conv: Conv::Nz,
        diag: false,
    },
    Binary {
        key: "problem",
        name: "Problem",
        dc: "problem",
        from: "calc_problem",
        conv: Conv::Nz,
        diag: false,
    },
    Binary {
        key: "ac_in_present",
        name: "AC input present",
        dc: "power",
        from: "calc_ac_in_present",
        conv: Conv::Nz,
        diag: false,
    },
    Binary {
        key: "dc_input_active",
        name: "DC input active",
        dc: "power",
        from: "mppt_chg_state",
        conv: Conv::Nz,
        diag: false,
    },
    Binary {
        key: "dc24_active",
        name: "24 V output active",
        dc: "power",
        from: "mppt_dc24_state",
        conv: Conv::Nz,
        diag: true,
    },
];

/// Per-pack sensors. Keys here are bare; the main pack's get a `main_battery_`
/// prefix inside the main device.
pub const PACK_SENSORS: &[Sensor] = &[
    m(
        "battery_level",
        "Battery level",
        "%",
        "battery",
        "bms_soc_f32",
    ),
    dg(m("voltage", "Voltage", "V", "voltage", "bms_vol")),
    dg(m("current", "Current", "A", "current", "bms_amp")),
    m("power", "Power", "W", "power", "calc_power"),
    m("input_power", "Input power", "W", "power", "bms_in_w"),
    m("output_power", "Output power", "W", "power", "bms_out_w"),
    dg(m(
        "temperature",
        "Temperature",
        "\u{b0}C",
        "temperature",
        "bms_temp",
    )),
    dg(m(
        "cell_temperature_max",
        "Cell temperature max",
        "\u{b0}C",
        "temperature",
        "bms_cell_max_t",
    )),
    hid(m(
        "cell_temperature_min",
        "Cell temperature min",
        "\u{b0}C",
        "temperature",
        "bms_cell_min_t",
    )),
    hid(m(
        "mos_temperature_max",
        "MOSFET temperature max",
        "\u{b0}C",
        "temperature",
        "bms_mos_max_t",
    )),
    hid(m(
        "mos_temperature_min",
        "MOSFET temperature min",
        "\u{b0}C",
        "temperature",
        "bms_mos_min_t",
    )),
    Sensor {
        sc: "total_increasing",
        ..dg(m("cycles", "Cycles", "", "", "bms_cycles"))
    },
    dg(m("state_of_health", "State of health", "%", "", "bms_soh")),
    dg(m(
        "capacity_remaining",
        "Remaining capacity",
        "mAh",
        "",
        "bms_remain_mah",
    )),
    dg(m(
        "capacity_full",
        "Full capacity",
        "mAh",
        "",
        "bms_full_mah",
    )),
    hid(m(
        "capacity_design",
        "Design capacity",
        "mAh",
        "",
        "bms_design_mah",
    )),
    dg(m(
        "cell_voltage_max",
        "Cell voltage max",
        "V",
        "voltage",
        "bms_cell_max_v",
    )),
    dg(m(
        "cell_voltage_min",
        "Cell voltage min",
        "V",
        "voltage",
        "bms_cell_min_v",
    )),
    dg(m(
        "cell_voltage_delta",
        "Cell voltage spread",
        "mV",
        "",
        "calc_cell_delta_mv",
    )),
    mins(dg(m(
        "remain_time",
        "Remaining time",
        "",
        "",
        "bms_remain_min",
    ))),
    hid(m("error_code", "Error code", "", "", "bms_err")),
    hid(m("fault_code", "Fault code", "", "", "bms_fault")),
    hid(m(
        "charge_current_request",
        "Charge current request",
        "A",
        "current",
        "bms_tag_chg_amp",
    )),
    hid(tx("firmware", "Firmware", "", "bms_ver")),
];

pub const MAX_CELLS: usize = 16;
pub const MAX_CELL_TEMPS: usize = 4;

pub fn cell_key(n: usize) -> String {
    format!("cell_{n:02}_voltage")
}
pub fn cell_temp_key(n: usize) -> String {
    format!("cell_temperature_{n}")
}

fn put(out: &mut Map<String, Value>, key: &str, b: &Block, from: &str, c: Conv) {
    out.insert(
        key.to_string(),
        b.get(from).map_or(Value::Null, |v| convert(v, c)),
    );
}

/// The state JSON of the main device.
pub fn main_state(s: &Snapshot) -> Map<String, Value> {
    let mut o = Map::new();
    for x in SENSORS {
        put(&mut o, x.key, &s.flat, x.from, x.conv);
    }
    for x in BINARIES {
        put(&mut o, x.key, &s.flat, x.from, x.conv);
    }
    for c in CONTROLS {
        put_control(&mut o, c, s);
    }
    if let Some(p) = &s.packs[0] {
        for (k, v) in pack_state(p) {
            o.insert(format!("main_battery_{k}"), v);
        }
    }
    o
}

fn put_control(o: &mut Map<String, Value>, c: &Control, s: &Snapshot) {
    put(o, c.key, &s.flat, c.from, c.conv);
}

/// The state JSON of one pack (bare keys).
pub fn pack_state(p: &Pack) -> Map<String, Value> {
    let mut o = Map::new();
    for x in PACK_SENSORS {
        let from = if x.key == "battery_level" && !p.map.contains_key(x.from) {
            "bms_soc"
        } else {
            x.from
        };
        put(&mut o, x.key, &p.map, from, x.conv);
    }
    for n in 1..=MAX_CELLS {
        o.insert(
            cell_key(n),
            p.cells.get(n - 1).map_or(Value::Null, |v| json!(v)),
        );
    }
    for n in 1..=MAX_CELL_TEMPS {
        o.insert(
            cell_temp_key(n),
            p.temps.get(n - 1).map_or(Value::Null, |v| json!(v)),
        );
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::testutil::loaded;
    use std::collections::HashSet;

    #[test]
    fn keys_are_unique_across_every_table() {
        let mut seen = HashSet::new();
        for k in SENSORS
            .iter()
            .map(|s| s.key)
            .chain(BINARIES.iter().map(|b| b.key))
            .chain(CONTROLS.iter().map(|c| c.key))
        {
            assert!(seen.insert(k), "duplicate key {k}");
        }
        let mut seen = HashSet::new();
        for s in PACK_SENSORS {
            assert!(seen.insert(s.key), "duplicate pack key {}", s.key);
        }
    }

    #[test]
    fn every_source_field_exists_in_a_real_snapshot() {
        let s = loaded();
        let st = main_state(&s);
        let missing: Vec<_> = SENSORS
            .iter()
            .map(|x| (x.key, x.from))
            .chain(BINARIES.iter().map(|x| (x.key, x.from)))
            .chain(CONTROLS.iter().map(|x| (x.key, x.from)))
            .filter(|(k, _)| st[*k].is_null())
            .collect();
        // Not reported by this firmware (the MPPT frame ends at byte 66) or
        // no value right now (the unit says "nothing to report").
        let allowed = [
            "remain_charge",
            "remain_discharge",
            "remain_display",
            "mppt_standby",
        ];
        for (k, f) in &missing {
            assert!(
                allowed.contains(k) || f.starts_with("mppt_cfg_ac") || f.contains("standby"),
                "no value for {k} from {f}"
            );
        }
        let p = pack_state(s.packs[1].as_ref().unwrap());
        for x in PACK_SENSORS {
            assert!(!p[x.key].is_null(), "pack key {} empty", x.key);
        }
        assert!(!p[&cell_key(15)].is_null());
        assert!(p[&cell_key(16)].is_null());
    }

    #[test]
    fn conversions() {
        assert_eq!(convert(&Val::I(8_639_940), Conv::Minutes), Value::Null);
        assert_eq!(convert(&Val::I(5476), Conv::Minutes), json!(5476));
        assert_eq!(convert(&Val::I(0), Conv::Zero), json!(true));
        assert_eq!(convert(&Val::I(0x80 | 55), Conv::Bit7), json!(true));
        assert_eq!(convert(&Val::I(0x80 | 55), Conv::Low7), json!(55));
        assert_eq!(
            convert(&Val::I(60), Conv::Label(&[("1 min", 60)])),
            json!("1 min")
        );
        assert_eq!(
            convert(&Val::I(61), Conv::Label(&[("1 min", 60)])),
            Value::Null
        );
        assert_eq!(convert(&Val::I(8000), Conv::Div(1000.0)), json!(8.0));
    }
}
