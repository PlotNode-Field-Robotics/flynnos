//! Register decoding for the EG4 3000EHV-48, per the HotNoob
//! PythonProtocolGateway map (Apache-2.0; see NOTICE). Numbers are signed 16-bit
//! unless the map says USHORT, then scaled. Nothing here does I/O.

use serde_json::{Map, Value, json};

/// Live data block: registers 200..=234.
pub const LIVE_START: u16 = 200;
pub const LIVE_COUNT: u16 = 35;
/// Settings block: registers 300..=337.
pub const SETTINGS_START: u16 = 300;
pub const SETTINGS_COUNT: u16 = 38;
/// Second settings block: 406..=420 (turn-on mode at 406, remote switch at 420).
pub const SETTINGS2_START: u16 = 406;
pub const SETTINGS2_COUNT: u16 = 15;
/// Fault flags: registers 100 and 101.
pub const FAULT_START: u16 = 100;
/// Warning flags: registers 108 and 109.
pub const WARNING_START: u16 = 108;
/// ASCII serial number: registers 186..=197.
pub const SERIAL_START: u16 = 186;
pub const SERIAL_COUNT: u16 = 12;

fn s16(v: u16) -> i16 {
    v as i16
}

fn scaled(v: u16, scale: f64) -> f64 {
    // Round to the scale's own precision so 0.1 steps print as 53.8, not 53.800000000000004.
    let x = f64::from(s16(v)) * scale;
    (x * 1000.0).round() / 1000.0
}

/// Register 201.
pub fn working_mode_name(v: u16) -> &'static str {
    match v {
        0 => "Power On",
        1 => "Standby",
        2 => "Mains",
        3 => "Off-Grid",
        4 => "Bypass",
        5 => "Charging",
        6 => "Fault",
        _ => "Unknown",
    }
}

/// The names `working_mode_name` can return, for the HA enum sensor.
pub const WORKING_MODES: [&str; 8] = [
    "Power On", "Standby", "Mains", "Off-Grid", "Bypass", "Charging", "Fault", "Unknown",
];

/// Fault bits of registers 100..101 (bit 0 is the low bit of register 101).
pub const FAULT_BITS: [(u32, &str); 24] = [
    (1, "Over temperature of DCDC module"),
    (2, "Battery over voltage"),
    (4, "Output short circuited"),
    (5, "Over inverter voltage"),
    (6, "Output over load"),
    (7, "Bus over voltage"),
    (8, "Bus soft start timed out"),
    (9, "PV over current"),
    (10, "PV over voltage"),
    (11, "Battery over current"),
    (12, "Inverter over current"),
    (13, "Bus low voltage"),
    (15, "Inverter DC component too high"),
    (17, "Output current zero bias too large"),
    (18, "Inverter current zero bias too large"),
    (19, "Battery current zero bias too large"),
    (20, "PV current zero bias too large"),
    (21, "Inverter low voltage"),
    (22, "Inverter negative power protection"),
    (23, "Parallel host lost"),
    (24, "Parallel synchronization abnormal"),
    (26, "Parallel versions incompatible"),
    (0, "Reserved bit 0"),
    (3, "Reserved bit 3"),
];

/// Warning bits of registers 108..109.
pub const WARNING_BITS: [(u32, &str); 19] = [
    (0, "Mains zero crossing lost"),
    (1, "Mains waveform abnormal"),
    (2, "Mains over voltage"),
    (3, "Mains low voltage"),
    (4, "Mains over frequency"),
    (5, "Mains low frequency"),
    (6, "PV low voltage"),
    (7, "Over temperature"),
    (8, "Battery low voltage"),
    (9, "Battery not connected"),
    (10, "Overload"),
    (11, "Battery equalization charging"),
    (12, "Battery low, not yet recharged to recovery point"),
    (13, "Output power derating"),
    (14, "Fan blocked"),
    (15, "PV energy too low to use"),
    (16, "Parallel communication interrupted"),
    (17, "Parallel output mode inconsistent"),
    (18, "Parallel battery voltage difference too large"),
];

/// Combine two registers into one 32-bit flag word. The map gives "100~101"
/// without saying which half is high; the first register is the high word
/// (big-endian, like the rest of Modbus). Verified on hardware (bench test
/// 2026-12-07, two EG4 3000EHV-48 off-grid units): warnings 108..109 read
/// 0x0000 0x0001, which is "Mains zero crossing lost" (bit 0 in register 109),
/// correct for units with no mains.
pub fn flags32(hi: u16, lo: u16) -> u32 {
    (u32::from(hi) << 16) | u32::from(lo)
}

/// Names of the set bits, in bit order. Reserved bits are never named.
pub fn flag_names(word: u32, table: &[(u32, &'static str)]) -> Vec<&'static str> {
    let mut set: Vec<(u32, &'static str)> = table
        .iter()
        .copied()
        .filter(|(bit, name)| word & (1 << bit) != 0 && !name.starts_with("Reserved"))
        .collect();
    set.sort_by_key(|(bit, _)| *bit);
    set.into_iter().map(|(_, n)| n).collect()
}

/// Live values, registers 200..=234.
#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    pub working_mode: u16,
    pub mains_voltage: f64,
    pub mains_frequency: f64,
    pub mains_power: f64,
    pub inverter_voltage: f64,
    pub inverter_current: f64,
    pub inverter_frequency: f64,
    pub inverter_power: f64,
    pub inverter_charging_power: f64,
    pub output_voltage: f64,
    pub output_current: f64,
    pub output_frequency: f64,
    pub output_power: f64,
    pub output_apparent_power: f64,
    pub battery_voltage: f64,
    pub battery_current: f64,
    pub battery_power: f64,
    pub pv_voltage: f64,
    pub pv_current: f64,
    pub pv_power: f64,
    pub pv_charging_power: f64,
    pub load_percent: f64,
    pub dcdc_temperature: f64,
    pub inverter_temperature: f64,
    /// Register 229. Reads 0 when there is no BMS link, so it is decoded but not published.
    pub battery_percent: u16,
    /// Register 232 (same quantity as 216 on this model).
    pub battery_current_avg: f64,
    pub inverter_charging_current: f64,
    pub pv_charging_current: f64,
}

/// Decode the live block. `regs` is registers 200.. and must hold 35 values.
pub fn decode_live(regs: &[u16]) -> Option<Live> {
    if regs.len() < usize::from(LIVE_COUNT) {
        return None;
    }
    let r = |reg: u16| regs[usize::from(reg - LIVE_START)];
    Some(Live {
        working_mode: r(201),
        mains_voltage: scaled(r(202), 0.1),
        mains_frequency: scaled(r(203), 0.01),
        mains_power: scaled(r(204), 1.0),
        inverter_voltage: scaled(r(205), 0.1),
        inverter_current: scaled(r(206), 0.1),
        inverter_frequency: scaled(r(207), 0.01),
        inverter_power: scaled(r(208), 1.0),
        inverter_charging_power: scaled(r(209), 1.0),
        output_voltage: scaled(r(210), 0.1),
        output_current: scaled(r(211), 0.1),
        output_frequency: scaled(r(212), 0.01),
        output_power: scaled(r(213), 1.0),
        output_apparent_power: scaled(r(214), 1.0),
        battery_voltage: scaled(r(215), 0.1),
        battery_current: scaled(r(216), 0.1),
        battery_power: scaled(r(217), 1.0),
        pv_voltage: scaled(r(219), 0.1),
        pv_current: scaled(r(220), 0.1),
        pv_power: scaled(r(223), 1.0),
        pv_charging_power: scaled(r(224), 1.0),
        load_percent: scaled(r(225), 1.0),
        dcdc_temperature: scaled(r(226), 1.0),
        inverter_temperature: scaled(r(227), 1.0),
        battery_percent: r(229),
        battery_current_avg: scaled(r(232), 0.1),
        inverter_charging_current: scaled(r(233), 0.1),
        pv_charging_current: scaled(r(234), 0.1),
    })
}

/// The ASCII serial number from registers 186..=197 (two characters per
/// register, high byte first). Trailing NULs and spaces are trimmed. Anything
/// not printable ASCII makes this `None`. It is private: never log it.
pub fn decode_serial(regs: &[u16]) -> Option<String> {
    if regs.len() < usize::from(SERIAL_COUNT) {
        return None;
    }
    let mut bytes = Vec::with_capacity(24);
    for r in &regs[..usize::from(SERIAL_COUNT)] {
        bytes.extend_from_slice(&r.to_be_bytes());
    }
    while matches!(bytes.last(), Some(0) | Some(b' ')) {
        bytes.pop();
    }
    if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Everything decoded for one device in one cycle.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Snapshot {
    pub live: Option<Live>,
    pub faults: Option<u32>,
    pub warnings: Option<u32>,
    /// Raw settings registers by number (300..=337 and 406..=420 as read).
    pub settings: std::collections::BTreeMap<u16, u16>,
}

/// The text for one flag word. No bit set is "OK": Home Assistant shows a
/// payload of "None" as unknown, which is what bits without a name still get.
fn flag_text(word: u32, table: &[(u32, &'static str)]) -> String {
    if word == 0 {
        return "OK".to_string();
    }
    let names = flag_names(word, table);
    if names.is_empty() {
        "None".to_string()
    } else {
        names.join(", ")
    }
}

impl Snapshot {
    /// The state JSON that goes to MQTT. Keys match the sensor table.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        if let Some(l) = &self.live {
            let nums: [(&str, f64); 26] = [
                ("mains_voltage", l.mains_voltage),
                ("mains_frequency", l.mains_frequency),
                ("mains_power", l.mains_power),
                ("inverter_voltage", l.inverter_voltage),
                ("inverter_current", l.inverter_current),
                ("inverter_frequency", l.inverter_frequency),
                ("inverter_power", l.inverter_power),
                ("inverter_charging_power", l.inverter_charging_power),
                ("output_voltage", l.output_voltage),
                ("output_current", l.output_current),
                ("output_frequency", l.output_frequency),
                ("output_power", l.output_power),
                ("output_apparent_power", l.output_apparent_power),
                ("battery_voltage", l.battery_voltage),
                ("battery_current", l.battery_current),
                ("battery_power", l.battery_power),
                ("pv_voltage", l.pv_voltage),
                ("pv_current", l.pv_current),
                ("pv_power", l.pv_power),
                ("pv_charging_power", l.pv_charging_power),
                ("load_percent", l.load_percent),
                ("dcdc_temperature", l.dcdc_temperature),
                ("inverter_temperature", l.inverter_temperature),
                ("inverter_charging_current", l.inverter_charging_current),
                ("pv_charging_current", l.pv_charging_current),
                ("battery_current_avg", l.battery_current_avg),
            ];
            for (k, v) in nums {
                m.insert(k.to_string(), json!(v));
            }
            m.insert(
                "working_mode".into(),
                json!(working_mode_name(l.working_mode)),
            );
        }
        if let Some(f) = self.faults {
            m.insert("fault".into(), json!(flag_text(f, &FAULT_BITS)));
            m.insert(
                "fault_active".into(),
                json!(if f != 0 { "ON" } else { "OFF" }),
            );
        }
        if let Some(w) = self.warnings {
            m.insert("warning".into(), json!(flag_text(w, &WARNING_BITS)));
        }
        for (&r, &raw) in &self.settings {
            if let Some(reg) = crate::registers::by_reg(r) {
                match &reg.kind {
                    crate::registers::Kind::Number { .. } => {
                        // Numbers go out as JSON numbers in engineering units.
                        if let Ok(n) = reg.display(raw).parse::<f64>() {
                            m.insert(format!("cfg_{}", reg.key), json!(n));
                        }
                    }
                    _ => {
                        m.insert(format!("cfg_{}", reg.key), json!(reg.display(raw)));
                    }
                }
            }
        }
        Value::Object(m)
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    /// A live block (registers 200..=234) with the given values set and the rest 0.
    pub fn live_block(set: &[(u16, u16)]) -> Vec<u16> {
        let mut regs = vec![0u16; usize::from(LIVE_COUNT)];
        for &(reg, v) in set {
            regs[usize::from(reg - LIVE_START)] = v;
        }
        regs
    }

    /// Inverter 1 from the 2026-12-07 findings: off-grid, 117.6 V out, about
    /// 1.67 kW load, battery 53.8 V, PV 330 V / 12.8 A / 4.2 kW.
    pub fn inverter_one() -> Vec<u16> {
        live_block(&[
            (201, 3),
            (210, 1176),
            (211, 142),
            (212, 6000),
            (213, 1670),
            (215, 538),
            (219, 3300),
            (220, 128),
            (223, 4200),
            (225, 56),
            (226, 41),
            (227, 47),
        ])
    }

    /// Inverter 2 from the same findings: off-grid, about 0 W load, PV 148 V /
    /// 1.4 A / 211 W.
    pub fn inverter_two() -> Vec<u16> {
        live_block(&[
            (201, 3),
            (210, 1176),
            (212, 6000),
            (215, 538),
            (219, 1480),
            (220, 14),
            (223, 211),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    #[test]
    fn inverter_one_matches_findings() {
        let l = decode_live(&inverter_one()).unwrap();
        assert_eq!(working_mode_name(l.working_mode), "Off-Grid");
        assert_eq!(l.output_voltage, 117.6);
        assert_eq!(l.output_power, 1670.0);
        assert_eq!(l.battery_voltage, 53.8);
        assert_eq!(l.pv_voltage, 330.0);
        assert_eq!(l.pv_current, 12.8);
        assert_eq!(l.pv_power, 4200.0);
        assert_eq!(l.output_frequency, 60.0);
        assert_eq!(l.load_percent, 56.0);
        assert_eq!(l.dcdc_temperature, 41.0);
        assert_eq!(l.inverter_temperature, 47.0);
        assert_eq!(l.battery_percent, 0);
    }

    #[test]
    fn inverter_two_matches_findings() {
        let l = decode_live(&inverter_two()).unwrap();
        assert_eq!(l.output_power, 0.0);
        assert_eq!(l.pv_voltage, 148.0);
        assert_eq!(l.pv_current, 1.4);
        assert_eq!(l.pv_power, 211.0);
    }

    #[test]
    fn signed_values_go_negative() {
        // -5.5 A battery current (discharging) and -300 W mains power.
        let regs = live_block(&[
            (216, (-55i16) as u16),
            (204, (-300i16) as u16),
            (226, (-3i16) as u16),
        ]);
        let l = decode_live(&regs).unwrap();
        assert_eq!(l.battery_current, -5.5);
        assert_eq!(l.mains_power, -300.0);
        assert_eq!(l.dcdc_temperature, -3.0);
    }

    #[test]
    fn short_blocks_are_none() {
        assert!(decode_live(&[0; 34]).is_none());
        assert!(decode_serial(&[0; 11]).is_none());
    }

    #[test]
    fn working_modes() {
        for (v, n) in [
            (0, "Power On"),
            (1, "Standby"),
            (2, "Mains"),
            (3, "Off-Grid"),
            (4, "Bypass"),
            (5, "Charging"),
            (6, "Fault"),
            (7, "Unknown"),
        ] {
            assert_eq!(working_mode_name(v), n);
            assert!(WORKING_MODES.contains(&n));
        }
    }

    #[test]
    fn flags() {
        assert!(flag_names(0, &FAULT_BITS).is_empty());
        // Register 100 = 0, register 101 = bit 6 (output over load) and bit 2.
        let w = flags32(0, (1 << 6) | (1 << 2));
        assert_eq!(
            flag_names(w, &FAULT_BITS),
            vec!["Battery over voltage", "Output over load"]
        );
        // A high-word bit: parallel host lost (bit 23).
        assert_eq!(
            flag_names(flags32(1 << 7, 0), &FAULT_BITS),
            vec!["Parallel host lost"]
        );
        // Reserved bits are never named.
        assert!(flag_names(1 | (1 << 3), &FAULT_BITS).is_empty());
        // Bench-verified word order: 108..109 = 0x0000 0x0001 is bit 0.
        assert_eq!(
            flag_names(flags32(0x0000, 0x0001), &WARNING_BITS),
            vec!["Mains zero crossing lost"]
        );
        let w = flags32(0, (1 << 8) | (1 << 14));
        assert_eq!(
            flag_names(w, &WARNING_BITS),
            vec!["Battery low voltage", "Fan blocked"]
        );
    }

    #[test]
    fn tables_cover_the_map() {
        // 27 fault bits b0..b26 in the map, 19 warning bits b0..b18.
        let mut bits: Vec<u32> = FAULT_BITS.iter().map(|(b, _)| *b).collect();
        bits.sort();
        // b14, b16 and b25 are "Reserve" in the map and omitted here.
        let want: Vec<u32> = (0..=26).filter(|b| ![14, 16, 25].contains(b)).collect();
        assert_eq!(bits, want);
        let mut wb: Vec<u32> = WARNING_BITS.iter().map(|(b, _)| *b).collect();
        wb.sort();
        assert_eq!(wb, (0..=18).collect::<Vec<u32>>());
    }

    fn pack(s: &str) -> Vec<u16> {
        let mut b = s.as_bytes().to_vec();
        b.resize(24, 0);
        b.chunks(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect()
    }

    #[test]
    fn serial_decodes_and_trims() {
        // A fake serial: not a real one.
        assert_eq!(
            decode_serial(&pack("TEST0000000001")).as_deref(),
            Some("TEST0000000001")
        );
        assert_eq!(decode_serial(&pack("")), None);
        let mut bad = pack("TEST0001");
        bad[0] = 0x0102;
        assert_eq!(decode_serial(&bad), None);
    }

    #[test]
    fn snapshot_json() {
        let snap = Snapshot {
            live: decode_live(&inverter_one()),
            faults: Some(0),
            warnings: Some(1 << 10),
            settings: [(324u16, 564u16), (301, 2), (335, 30)]
                .into_iter()
                .collect(),
        };
        let j = snap.to_json();
        assert_eq!(j["battery_voltage"], 53.8);
        assert_eq!(j["working_mode"], "Off-Grid");
        assert_eq!(j["fault"], "OK");
        assert_eq!(j["fault_active"], "OFF");
        assert_eq!(j["warning"], "Overload");
        assert_eq!(j["cfg_max_charging_voltage"], 56.4);
        assert_eq!(j["cfg_output_priority"], "PV-Battery-Utility");
        assert_eq!(j["cfg_eq_time"], 30.0);
        assert!(j.get("cfg_output_mode").is_none());
    }
}
