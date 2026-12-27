# EcoFlow DELTA Pro over local Wi-Fi (TCP 8055)

Add-on `addons/ecoflow-reader` ("FlynnOS EcoFlow"), crate `crates/ecoflow-reader`.
It reads every field the DELTA Pro pushes and offers every control the unit
accepts, published to MQTT with Home Assistant discovery.

## How the facts were gathered

- **Sources** (protocol facts only, no code copied; credit in `crates/ecoflow-reader/NOTICE`):
  - `vwt12eh8/hassio-ecoflow` (MIT, archived 2026-07): `ecoflow/send.py` (request builders), `ecoflow/receive.py` (parsers), `ecoflow/__init__.py` (CRC tables, products), `sensor.py`, `switch.py`, `number.py`, `select.py`, `binary_sensor.py` (what it exposes). https://github.com/vwt12eh8/hassio-ecoflow
  - `rabits/ha-ef-ble` (Apache-2.0): `eflib/devices/delta_pro.py` and `eflib/model/direct_*_heartbeat_pack.py`, `kit_info.py`: the same raw structs over Bluetooth, with more fields and the controls for AC always on, backup reserve, screen brightness and DC charging. https://github.com/rabits/ha-ef-ble
- **A real unit** (a DELTA Pro with one extra battery) was listened to over the LAN for about two minutes in total, plus 20 read-only requests. Every layout below was checked against the exact payload length of real frames and the values against each other (for example MPPT out_v x out_a = out_w, cell voltages against the pack's max and min, counters against power over time). "Confirmed" below means that. **No write of any kind has been sent to the real unit.** Controls are therefore "from source only" until tested live (test plan in the PR).
- The unit does **not** need to be asked for most things: it pushes a frame of each kind on its own (see the catalogue).

## Transport and framing

TCP port 8055, no encryption, no login. All integers little endian.

```text
aa 02 | len u16 | crc8 | flags | seq u32 | tag u16 | src | dst | cmd_set | cmd_id | payload (len) | crc16
```

- `crc8`: CRC-8 (polynomial 0x07, init 0) of the first 4 bytes.
- `crc16`: CRC-16/ARC (0xA001 reflected, init 0) of everything before it, low byte first.
- Requests from us: `flags` 0x0d, `seq` and `tag` zero, `src` 0x20. The unit's pushes use `flags` 0x0c, 0x0e or 0x0f and a counter in `seq`. If bits 5-6 of `flags` equal 1 the payload is XORed with the next byte (never seen on this unit; handled).
- Addresses (`src` of what the unit sends): 2 power delivery (PD), 3 energy management (EMS) and the main battery, 4 inverter, 5 solar/DC input (MPPT), 6 extra batteries, 50 the Wi-Fi module itself.
- One bad frame (CRC mismatch) was seen in 2 minutes. The decoder drops one byte and looks for the next `aa 02` with good checksums.
- One client at a time is the safe assumption; the add-on keeps one connection.

## Frame catalogue

Direction "push" = the unit sends it unasked. Rates are from a 75 s listen.

| src | set | id | direction | length | rate | what | source | confirmed on the unit |
|---:|---:|---:|---|---:|---|---|---|---|
| 2 | 1 | 5 | push, or reply to a request | 44 | 3 s | product info: u16 product (14 = DELTA Pro), u16 module, 8 bytes, 20-char firmware build date. Used to refuse other products. | receive.py / `get_product_info` | yes |
| 3,4,5,6,50 | 1 | 5 | push | 44 | 3 s each | same, per module | same | yes |
| 2 | 1 | 64 | reply | 12 | on request | chip id text | send.py `get_cpu_id` | yes (not used) |
| 2, 6 | 1 | 65 | reply | 36 | on request | serial number frames (hold the serial; **never requested by the add-on**) | send.py | yes (not used) |
| 2 | 32 | 2 | push | 121 | 3 s | PD status (table below) | receive.py `parse_pd_delta`, ble `DirectPdHeartbeatPack` | yes |
| 3 | 32 | 2 | push | 55 | 0.75 s | EMS status | `parse_ems_delta`, `DirectEmsDeltaHeartbeatPack` | yes |
| 4 | 32 | 2 | push | 72 | 3 s | inverter status | `parse_inverter_delta`, `DirectInvDeltaHeartbeatPack` | yes |
| 5 | 32 | 2 | push | 66 | 3 s | MPPT / DC input status | ble `DirectMpptHeartbeatPack` (vwt's MPPT list disagrees after byte 60; the BLE one matches the 8000 mA reply) | yes |
| 3 and 6 | 32 | 50 | push | 188 | 0.8 s each | battery pack status, `num` byte 0 = main, 1 = extra 1, 2 = extra 2 (table below) | `parse_bms_delta`, `DirectBmsMDeltaHeartbeatPack`; cells and temperatures found on the real unit | yes |
| 3 | 3 | 14 | push | 83 | 0.5 s | extra-battery list: 5-byte header, then 39-byte slots (available flag, serial, product, state, power, SOC) | ble `AllKitDetailData` | yes |
| 5 | 32 | 72 | reply to a request with no data | 4 | on request | DC charging current limit, mA | send.py `get_dc_in_current` | yes (8000) |
| 5 | 32 | 82 | reply | 1 | on request | DC input mode | send.py | yes (0) |

**Dangerous look-alike:** on a DELTA Pro, `get_dc_in_type` in send.py is `5/32/82` with data `00`, which is byte-for-byte the **set** request for "Auto" (`set_dc_in_type(0)`). The add-on never sends it. (It was sent once during probing; the unit's DC input mode was already 0 = Auto before and after, from the pushed MPPT frames.)

The only request the add-on sends on its own is `5/32/72` with no data (a read), once after the link comes up and every `slow_interval_s`. Everything else is a push.

## Status fields

#### PD, `src 2, set 32, id 2` (121 bytes)

Everything in this frame is decoded; the payload is consumed exactly.

"unit shows 0 only" means the value was 0 (nothing plugged in, feature off), so its scaling and meaning are from the sources and not checked.

| offset | field | type | divisor | confirmed | note |
|---:|---|---|---:|---|---|
| 0 | `pd_model` | U8 |  | yes | 2 on this unit |
| 1 | `pd_err` | U32 |  | unit shows 0 only |  |
| 5 | `pd_ver` | Ver |  | yes | bytes reversed, a.b.c.d |
| 9 | `pd_wifi_ver` | Ver |  | yes |  |
| 13 | `pd_wifi_auto_recovery` | U8 |  | unit shows 0 only |  |
| 14 | `pd_soc` | U8 |  | yes |  |
| 15 | `pd_out_w` | U16 |  | yes |  |
| 17 | `pd_in_w` | U16 |  | yes |  |
| 19 | `pd_remain_min` | I32 |  | yes | minutes; 8639940 = nothing to report |
| 23 | `pd_beep` | U8 |  | yes | 0 = beeper ON, 1 = off |
| 24 | `pd_dc_out_state` | U8 |  | yes | meaning unclear (1 here); not published |
| 25 | `pd_usb1_w` | U8 |  | unit shows 0 only |  |
| 26 | `pd_usb2_w` | U8 |  | unit shows 0 only |  |
| 27 | `pd_qc1_w` | U8 |  | unit shows 0 only |  |
| 28 | `pd_qc2_w` | U8 |  | unit shows 0 only |  |
| 29 | `pd_typec1_w` | U8 |  | unit shows 0 only |  |
| 30 | `pd_typec2_w` | U8 |  | unit shows 0 only |  |
| 31 | `pd_typec1_temp` | I8 |  | yes |  |
| 32 | `pd_typec2_temp` | I8 |  | yes |  |
| 33 | `pd_car_state` | U8 |  | unit shows 0 only |  |
| 34 | `pd_car_w` | U8 |  | unit shows 0 only |  |
| 35 | `pd_car_temp` | I8 |  | unit shows 0 only |  |
| 36 | `pd_standby_min` | U16 |  | unit shows 0 only |  |
| 38 | `pd_lcd_off_s` | U16 |  | yes | screen timeout seconds |
| 40 | `pd_lcd_brightness` | U8 |  | yes | bit 7 = auto brightness, low 7 bits = level |
| 41 | `pd_e_car_in` | U32 |  | yes | lifetime Wh, counters moved at Wh rate |
| 45 | `pd_e_mppt_in` | U32 |  | yes | lifetime Wh |
| 49 | `pd_e_ac_in` | U32 |  | yes | lifetime Wh (includes pass-through) |
| 53 | `pd_e_car_out` | U32 |  | yes | lifetime Wh |
| 57 | `pd_e_ac_out` | U32 |  | yes | lifetime Wh |
| 61 | `pd_t_usb` | U32 |  | unit shows 0 only | seconds in use |
| 65 | `pd_t_usbqc` | U32 |  | yes |  |
| 69 | `pd_t_typec` | U32 |  | yes |  |
| 73 | `pd_t_car_out` | U32 |  | yes |  |
| 77 | `pd_t_ac_out` | U32 |  | yes |  |
| 81 | `pd_t_car_in` | U32 |  | yes |  |
| 85 | `pd_t_mppt` | U32 |  | yes |  |
| 89 | `_pd_reserved (skipped)` | Skip(2) |  | yes |  |
| 91 | `pd_ext_rj45` | U8 |  | unit shows 0 only |  |
| 92 | `pd_ext_3p8` | U8 |  | unit shows 0 only |  |
| 93 | `pd_ext_4p8` | U8 |  | yes | 1 here; not published |
| 94 | `pd_sys_chg_dsg` | U8 |  | yes | 1 here; not published |
| 95 | `pd_wifi_rssi` | U8 |  | unit shows 0 only |  |
| 96 | `pd_wireless_w` | U8 |  | unit shows 0 only |  |
| 97 | `pd_screen_state` | Raw(14) |  | yes | 14 raw bytes; not published |
| 111 | `pd_ac_auto` | U8 |  | yes | AC always on |
| 112 | `pd_min_ac_out_soc` | U8 |  | yes | AC always-on minimum level, % |
| 113 | `pd_ac_out_pause` | U8 |  | unit shows 0 only |  |
| 114 | `pd_backup_en` | U8 |  | unit shows 0 only | backup reserve on |
| 115 | `pd_backup_soc` | U8 |  | yes | backup reserve level, % |
| 116 | `pd_hysteresis` | U8 |  | yes | 5 here; not published |
| 117 | `pd_relay_count` | U32 |  | unit shows 0 only |  |

#### EMS, `src 3, set 32, id 2` (55 bytes)

The last 9 bytes (`00 00 24 00 00 00 00 03 01` here) are not in either source and are not decoded.



| offset | field | type | divisor | confirmed | note |
|---:|---|---|---:|---|---|
| 0 | `ems_chg_state` | U8 |  | yes |  |
| 1 | `ems_chg_cmd` | U8 |  | unit shows 0 only |  |
| 2 | `ems_dsg_cmd` | U8 |  | unit shows 0 only |  |
| 3 | `ems_chg_vol` | U32 | 1000.0 | yes | mV / 1000. Not the measured voltage (52.0 V vs 50.0 V on the pack): a charge request |
| 7 | `ems_chg_amp` | U32 | 1000.0 | yes | mA / 1000, 130 A: a charge current request |
| 11 | `ems_fan` | U8 |  | unit shows 0 only |  |
| 12 | `ems_max_soc` | U8 |  | yes | charge limit % |
| 13 | `ems_bms_model` | U8 |  | yes |  |
| 14 | `ems_lcd_soc` | U8 |  | yes | integer SOC shown on screen |
| 15 | `ems_ups` | U8 |  | unit shows 0 only |  |
| 16 | `ems_warn` | U8 |  | unit shows 0 only |  |
| 17 | `ems_chg_remain_min` | U32 |  | yes |  |
| 21 | `ems_dsg_remain_min` | U32 |  | yes |  |
| 25 | `ems_normal` | U8 |  | yes |  |
| 26 | `ems_soc_f32` | F32 |  | yes | overall SOC, 2 decimals |
| 30 | `ems_bms_conn` | Raw(3) |  | yes | raw `03 03 00`: main, extra 1, extra 2 connected flags |
| 33 | `ems_max_avail` | U8 |  | yes |  |
| 34 | `ems_open_idx` | U8 |  | yes |  |
| 35 | `ems_vmin` | U32 | 1000.0 | yes | mV / 1000 |
| 39 | `ems_vmax` | U32 | 1000.0 | yes | mV / 1000 |
| 43 | `ems_min_dsg_soc` | U8 |  | yes | discharge limit % |
| 44 | `ems_gen_start` | U8 |  | unit shows 0 only | generator auto start % |
| 45 | `ems_gen_stop` | U8 |  | yes | generator auto stop % |
| 46 | `ems_tail` | Raw(9) |  | yes | 9 bytes after the documented fields, not decoded |

#### Inverter, `src 4, set 32, id 2` (72 bytes)

The layout is the "Delta" order (as vwt12eh8 and the BLE `DirectInvDeltaHeartbeatPack`). The BLE library also defines a differently ordered "DeltaPro" pack; the real frame matches the Delta order (AC output on, 60 Hz, 120 V, 800 W AC charging at the right offsets), not that one.



| offset | field | type | divisor | confirmed | note |
|---:|---|---|---:|---|---|
| 0 | `inv_err` | U32 |  | unit shows 0 only |  |
| 4 | `inv_ver` | Ver |  | yes |  |
| 8 | `inv_charger_type` | U8 |  | unit shows 0 only |  |
| 9 | `inv_in_w` | U16 |  | unit shows 0 only |  |
| 11 | `inv_out_w` | U16 |  | yes |  |
| 13 | `inv_type` | U8 |  | unit shows 0 only |  |
| 14 | `inv_out_v` | U32 | 1000.0 | yes | mV / 1000 |
| 18 | `inv_out_a` | U32 | 1000.0 | yes | mA / 1000 |
| 22 | `inv_out_hz` | U8 |  | yes | Hz |
| 23 | `inv_acin_v` | U32 | 1000.0 | unit shows 0 only |  |
| 27 | `inv_acin_a` | U32 | 1000.0 | unit shows 0 only |  |
| 31 | `inv_acin_hz` | U8 |  | unit shows 0 only |  |
| 32 | `inv_out_temp` | I16 |  | yes | degrees C |
| 34 | `inv_dcin_v` | U32 | 1000.0 | yes | 85 V here; meaning unclear, hidden entity |
| 38 | `inv_dcin_a` | U32 | 1000.0 | yes |  |
| 42 | `inv_dcin_temp` | I16 |  | yes |  |
| 44 | `inv_fan` | U8 |  | unit shows 0 only |  |
| 45 | `inv_cfg_ac_en` | U8 |  | yes | AC output switch state |
| 46 | `inv_cfg_xboost` | U8 |  | unit shows 0 only | X-Boost |
| 47 | `inv_cfg_out_v` | U32 | 1000.0 | yes | mV / 1000 (120 V unit) |
| 51 | `inv_cfg_freq` | U8 |  | yes | 1 = 50 Hz, 2 = 60 Hz |
| 52 | `inv_work_mode` | U8 |  | unit shows 0 only |  |
| 53 | `inv_pause` | U8 |  | unit shows 0 only | 1 = AC charging paused |
| 54 | `inv_chg_mode` | U8 |  | yes | 2 = custom AC charge speed in use |
| 55 | `inv_fast_w` | U16 |  | unit shows 0 only |  |
| 57 | `inv_slow_w` | U16 |  | yes | AC charging speed set, W |
| 59 | `inv_standby_min` | U16 |  | unit shows 0 only | AC standby timeout, minutes |
| 61 | `inv_discharge_type` | U8 |  | unit shows 0 only |  |
| 62 | `inv_passby_auto` | U8 |  | unit shows 0 only |  |
| 63 | `inv_balance_mode` | U8 |  | unit shows 0 only |  |
| 64 | `inv_chg_rated_w` | U16 |  | unit shows 0 only | 0 here; if above 200 it is the AC charge maximum |
| 66 | `inv_gfci` | U8 |  | unit shows 0 only |  |
| 67 | `inv_tail` | Raw(5) |  | yes | 5 bytes, not decoded |

#### MPPT / DC input, `src 5, set 32, id 2` (66 bytes on this firmware)

Fields at offset 66 and above are not present on this unit; they decode if a firmware sends them.



| offset | field | type | divisor | confirmed | note |
|---:|---|---|---:|---|---|
| 0 | `mppt_fault` | U32 |  | unit shows 0 only |  |
| 4 | `mppt_ver` | Ver |  | yes |  |
| 8 | `mppt_in_v` | U32 | 10.0 | yes | / 10 |
| 12 | `mppt_in_a` | U32 | 100.0 | yes | / 100 |
| 16 | `mppt_in_w` | U16 | 10.0 | yes | / 10 |
| 18 | `mppt_out_v` | U32 | 10.0 | yes | / 10 |
| 22 | `mppt_out_a` | U32 | 100.0 | yes | / 100 (cross-check: out_v x out_a matches out_w) |
| 26 | `mppt_out_w` | U16 | 10.0 | yes | / 10 |
| 28 | `mppt_temp` | I16 |  | yes |  |
| 30 | `mppt_xt60_type` | U8 |  | yes |  |
| 31 | `mppt_cfg_chg_type` | U8 |  | yes | DC input mode: 0 Auto, 1 Solar, 2 Car (labels from source) |
| 32 | `mppt_chg_type` | U8 |  | yes |  |
| 33 | `mppt_chg_state` | U8 |  | yes | 1 while the DC input is charging |
| 34 | `mppt_a12_v` | U32 | 1000.0 | unit shows 0 only |  |
| 38 | `mppt_a12_a` | U32 | 1000.0 | unit shows 0 only |  |
| 42 | `mppt_a12_w` | U16 |  | unit shows 0 only |  |
| 44 | `mppt_car_v` | U32 | 10.0 | unit shows 0 only |  |
| 48 | `mppt_car_a` | U32 | 100.0 | unit shows 0 only |  |
| 52 | `mppt_car_w` | U16 | 10.0 | unit shows 0 only |  |
| 54 | `mppt_car_temp` | I16 |  | unit shows 0 only |  |
| 56 | `mppt_car_state` | U8 |  | unit shows 0 only | 12 V car output switch state |
| 57 | `mppt_dc24_temp` | I16 |  | yes |  |
| 59 | `mppt_dc24_state` | U8 |  | yes |  |
| 60 | `mppt_chg_pause` | U8 |  | unit shows 0 only |  |
| 61 | `mppt_cfg_dc_chg_ma` | U32 |  | yes | DC charging current limit, mA; equals the GET reply 8000 |
| 65 | `mppt_beep` | U8 |  | yes | last byte on this firmware (payload is 66 bytes); the fields after it are from source only |
| 66 | `mppt_cfg_ac_en` | U8 |  | source only (not in this firmware) |  |
| 67 | `mppt_cfg_xboost` | U8 |  | source only (not in this firmware) |  |
| 68 | `mppt_cfg_ac_out_v` | U32 | 1000.0 | source only (not in this firmware) |  |
| 72 | `mppt_cfg_ac_freq` | U8 |  | source only (not in this firmware) |  |
| 73 | `mppt_cfg_chg_w` | U16 |  | source only (not in this firmware) |  |
| 75 | `mppt_ac_standby_min` | U16 |  | source only (not in this firmware) |  |
| 77 | `mppt_discharge_type` | U8 |  | source only (not in this firmware) |  |
| 78 | `mppt_car_standby_min` | U16 |  | source only (not in this firmware) |  |
| 80 | `mppt_power_standby_min` | U16 |  | source only (not in this firmware) |  |
| 82 | `mppt_screen_standby_min` | U16 |  | source only (not in this firmware) |  |

#### Battery pack, `src 3 or 6, set 32, id 50` (188 bytes)

Fixed part, 69 bytes. After it (all confirmed on the unit): 5 unknown bytes (`03 00 00 07 00`), cell count (15), 15 cell voltages u16 mV, temperature count (4), 4 temperatures i16 degrees C. Then a `V0.0.0` string, a 16-byte serial (never read), and about 50 bytes of undecoded tail (several floats near the SOC; not published). The main pack frame comes from src 3 with `num` 0; the extra from src 6 with `num` 1.



| offset | field | type | divisor | confirmed | note |
|---:|---|---|---:|---|---|
| 0 | `bms_num` | U8 |  | yes | 0 main, 1 and 2 extra |
| 1 | `bms_type` | U8 |  | unit shows 0 only |  |
| 2 | `bms_cell_id` | U8 |  | unit shows 0 only |  |
| 3 | `bms_err` | U32 |  | unit shows 0 only |  |
| 7 | `bms_ver` | Ver |  | yes |  |
| 11 | `bms_soc` | U8 |  | yes |  |
| 12 | `bms_vol` | U32 | 1000.0 | yes | mV / 1000 |
| 16 | `bms_amp` | I32 | 1000.0 | yes | signed mA / 1000, negative = discharging |
| 20 | `bms_temp` | I8 |  | yes | degrees C |
| 21 | `bms_open_idx` | U8 |  | unit shows 0 only |  |
| 22 | `bms_design_mah` | U32 |  | yes | 80000 = 80 Ah |
| 26 | `bms_remain_mah` | U32 |  | yes | mAh |
| 30 | `bms_full_mah` | U32 |  | yes |  |
| 34 | `bms_cycles` | U32 |  | yes | cycles |
| 38 | `bms_soh` | U8 |  | yes |  |
| 39 | `bms_cell_max_v` | U16 | 1000.0 | yes | mV / 1000 |
| 41 | `bms_cell_min_v` | U16 | 1000.0 | yes | mV / 1000 |
| 43 | `bms_cell_max_t` | I8 |  | yes |  |
| 44 | `bms_cell_min_t` | I8 |  | yes |  |
| 45 | `bms_mos_max_t` | I8 |  | yes |  |
| 46 | `bms_mos_min_t` | I8 |  | yes |  |
| 47 | `bms_fault` | U8 |  | unit shows 0 only |  |
| 48 | `bms_bq_stat` | U8 |  | yes |  |
| 49 | `bms_tag_chg_amp` | U32 | 1000.0 | yes | mA / 1000, charge current request |
| 53 | `bms_soc_f32` | F32 |  | yes | 2 decimals |
| 57 | `bms_in_w` | U32 |  | yes |  |
| 61 | `bms_out_w` | U32 |  | yes |  |
| 65 | `bms_remain_min` | U32 |  | yes |  |

#### Extra-battery list, `src 3, set 3, id 14`

Header `protocol u8, data length u16, slot count u16`, then per slot (39 bytes): available u8, serial 16 (skipped), product u16, detail u16, state u8, app version u32, loader version u32, real power i32 (W, negative = discharging), SOC f32, SOC u8. Used for "is extra battery N present". Slot 2 is unused on this unit.

## Controls

All writes are `cmd_set 32`. "Read-back" is the pushed field that must show the new value in a frame newer than the write within `write_timeout_s` (default 10 s); otherwise the write is logged as MISMATCH and Last write says "NOT confirmed". Every control is **from source only** (not yet tried on the real unit). Ranges are checked before anything is sent.

| key | HA entity | frame dst / id | data | range | read-back field | source |
|---|---|---|---|---|---|---|
| `ac_out` | switch AC output | 4 / 66 | `[on, ff x6]` | ON, OFF | `inv_cfg_ac_en` | vwt `set_ac_out`, ble `enable_ac_ports` |
| `xboost` | switch X-Boost | 4 / 66 | `[ff, on, ff x5]` | ON, OFF | `inv_cfg_xboost` | same |
| `ac_frequency` | select 50/60 Hz | 4 / 66 | `[ff x6, 1 or 2]` | 50 Hz, 60 Hz | `inv_cfg_freq` | vwt `set_ac_out(freq=)` |
| `ac_charging` | switch AC charging (ON = not paused) | 4 / 69 | `[ff, ff, ff, ff, pause]` | ON, OFF | `inv_pause` | vwt `set_ac_in_limit(pause=)` |
| `ac_charge_speed` | number W | 4 / 69 | `[ff, ff, w lo, w hi, ff]` | 200 to 1800 W (2900 W on 230 V units, or the rated value if the unit reports one above 200), step 100 | `inv_slow_w` | vwt `set_ac_in_limit(watts)`, ble `set_ac_charging_speed` |
| `ac_standby_timeout` | select | 4 / 153 | u16 minutes | Never, 2, 4, 6, 12, 24 hours | `inv_standby_min` | vwt `set_ac_timeout`, ble `set_ac_standby_time` |
| `dc12_out` | switch 12 V car output | 5 / 81 | `[on]` | ON, OFF | `mppt_car_state` | vwt `set_dc_out` (Delta), ble `enable_dc_12v_port` |
| `dc_charge_current` | number A | 5 / 71 | u32 mA | 4, 6, 8 A | `mppt_cfg_dc_chg_ma` | vwt `set_dc_in_current`, ble `set_dc_charging_amps_max` |
| `dc_input_mode` | select | 5 / 82 | `[0 Auto, 1 Solar, 2 Car]` | Auto, Solar, Car | `mppt_cfg_chg_type` | vwt `set_dc_in_type` (labels from `_DC_IMPUTS`; the BLE code calls the same command "0 car 1 adapter ?", so the labels are the least certain thing here) |
| `beeper` | switch (ON = sound) | 2 / 38 | `[0 = sound, 1 = mute]` | ON, OFF | `pd_beep` | vwt `set_beep`, ble `enable_beeper` |
| `screen_timeout` | select | 2 / 39 | `[t lo, t hi, ff]` | Never, 10 s, 30 s, 1 min, 5 min, 30 min | `pd_lcd_off_s` | vwt `set_lcd`, ble `set_screen_timeout` |
| `screen_brightness` | number % | 2 / 39 | `[ff, ff, level + auto bit]` | 0 to 100 (auto bit kept) | `pd_lcd_brightness` low 7 bits | vwt `LcdBrightnessEntity`, ble `set_screen_brightness` |
| `screen_auto` | switch | 2 / 39 | `[ff, ff, level + 0x80 or not]` | ON, OFF | `pd_lcd_brightness` bit 7 | vwt `LcdAutoEntity` |
| `unit_timeout` | select | 2 / 33 | u16 minutes | Never, 30 min, 1, 2, 6, 12 hours | `pd_standby_min` | vwt `set_standby_timeout`, ble `set_unit_timeout` |
| `ac_always_on` | switch | 2 / 95 | `[on, current minimum level]` | ON, OFF | `pd_ac_auto` | ble `enable_ac_always_on` |
| `ac_always_on_level` | number % | 2 / 95 | `[current on/off, level]` | 0 to 100 (range not documented by either source; wide on purpose) | `pd_min_ac_out_soc` | ble `_min_ac_out_soc` |
| `energy_backup` | switch backup reserve | 2 / 94 | `[on, level (50 if unset), 0, 0]` | ON, OFF | `pd_backup_en` | ble `enable_energy_backup` |
| `backup_level` | number % | 2 / 94 | `[1, level, 0, 0]` | discharge limit to charge limit, only while backup reserve is on | `pd_backup_soc` | ble `set_energy_backup_battery_level` |
| `charge_limit` | number % | 3 / 49 | `[level]` | 30 to 100, above the discharge limit | `ems_max_soc` | vwt `set_level_max`, ble |
| `discharge_limit` | number % | 3 / 51 | `[level]` | 0 to 30, below the charge limit | `ems_min_dsg_soc` | vwt `set_level_min`, ble |
| `generator_start` | number % | 3 / 52 | `[level]` | 0 to 30 | `ems_gen_start` | vwt `set_generate_start`, ble |
| `generator_stop` | number % | 3 / 53 | `[level]` | 50 to 100 | `ems_gen_stop` | vwt `set_generate_stop`, ble |
| `power_off` | button Power off (only with `allow_writes` on) | 2 / 41 | u16 LE, `00 00` | payload `PRESS` only | none, never confirmed (see Write path) | vwt `close(value)` (the u16's meaning is not documented: nothing in vwt calls `close`; 0 is sent and the live test decides). Not in ha-ef-ble for the DELTA Pro. |

"AC charging speed" has two steps in the unit (a fast and a slow figure); the controls act on the one the app calls the custom speed (`inv_slow_w`, selected by `inv_chg_mode` = 2 on this unit).

### Known but not exposed

| what | frame | why not |
|---|---|---|
| factory reset | 2 / 3 | loses settings |
| solar priority | 2 / 92, `[on]` | the unit reports no field for it, so a write cannot be confirmed |
| DC standby time | 5 / 84, u16 minutes | the MPPT frame on this firmware stops before its read-back field |
| fan mode | 4 / 73 | River-only in the sources; no read-back on the Delta |
| lab / test mode | 4 / 84 | unknown purpose |
| ambient light, USB switch | 6 / 97, 2 / 34 | not on a DELTA Pro (vwt `NO_USB_SWITCH` lists product 14) |

## Home Assistant entities

- **Main device** ("EcoFlow DELTA Pro" by default): about 70 sensors (power, energy counters that work in the Energy dashboard, temperatures, per-port power, remaining times, versions and error codes; the rarely useful ones are created disabled), binary sensors (Charging, Problem, AC input present, DC input active, 24 V active, Wi-Fi link), the 22 controls above and the Power off button (writes on only), and the main battery pack's sensors prefixed "Main battery" (including 15 per-cell voltages and 4 cell temperatures, disabled by default).
- **Extra battery device** ("... Extra Battery"), linked to the main one, created when the unit reports it and gone (entities unavailable) when its frames stop for 15 s: level, voltage, current, power, temperatures, cycles, health, capacities, cell voltage spread, remaining time, cells, codes.
- With `allow_writes` off the controls appear as read-only sensors and binary sensors and there is no Power off button; turning it on replaces them with switch, number, select and button entities (the old ones are removed).
- Availability: `ecoflow_reader/<slug>/availability` goes `offline` when the link drops or no frame arrives for `stale_timeout_s` (one block missing for 15 s only turns its own values, and the computed values that need it, unknown), and the add-on's last will marks everything unavailable if the add-on dies. The "Wi-Fi link" binary sensor depends only on the add-on's own status topic, so it stays available and shows off, and it is announced at start-up even if the unit has never answered, so an automation can fail over to another integration (Bluetooth).

## Write path

`allow_writes` (default false) is the only gate (F-049, F-052). With it off: no switch, number, select or button entity exists (their discovery topics are cleared), the add-on does not subscribe to `.../set/+`, and `Engine::command` refuses every command anyway; the CLI sends only with both `--yes` and `--allow-writes`. Retained MQTT messages (replayed on subscribe) are ignored, so a stale retained `set` can never fire a write at start-up or after a reconnect.

For each command: the unit must be connected, a DELTA Pro (product id 14 from the product-info frame; nothing else is decoded before that), and its state fresh from this connection (the snapshot is reset on every reconnect). Then the range check (and a check against the unit's own limits, for example charge limit above discharge limit), the frame is sent, then the add-on waits for a newer pushed frame showing the value. **One write at a time:** a command that arrives while another waits for its read-back is refused, because some frames (2/32/94, 2/32/95, 2/32/39) are built from the current state and an overlapping write could undo the first. The result goes to the log (`write sent`, `write ok ... confirmed_in_ms`, `write MISMATCH ...`, `write refused ...`: control, value, old value, source; never an address or serial) and to the "Last write" sensor. Commands queued while the unit was unreachable, or older than 5 s when they would be sent, are dropped; so are redelivered (dup) messages and any that arrive before the broker has acknowledged the subscriptions of the current connection. Each drop is logged and shown in "Last write". A write still waiting when the link drops is logged as `write unknown ... not confirmed`, and Last write says `unknown, link lost, not confirmed`. `write sent` is logged only after the whole frame was written to the socket.

**Power off** has no read-back field. It is logged `write sent ... POWER OFF sent` and then `write unknown ... not confirmed` (the link closed or failed, the send failed, the program stopped, or no frame in the second half of `write_timeout_s`), or `write MISMATCH ... still reporting` if frames keep arriving. There is no `write ok` for it (FT-1942): the unit may close the link for another reason, and even a frame its TCP stack acknowledged is not one its program acted on.

An unknown power off is settled by one thing only, the unit's full state (product and all four main blocks) read on a new connection: `write MISMATCH ... the unit is on`, and Last write says `NOT confirmed, the unit is on (it did not switch off, or was switched on again)`; those two cannot be told apart. All four blocks read again on the same connection, or frames still arriving when the window ends, show it as on too, but only while that connection lasts: a unit that shuts down slowly still reports for a while, so when the link then ends the outcome is unknown again. A newer command that the unit confirms takes over Last write. A unit that stays away stays unknown for good. Home Assistant then shows the device (Last write included) unavailable and the Wi-Fi link sensor off, which means "no contact", never "confirmed off". The availability and Wi-Fi link topics are retained and neither says anything about power; the state topic is not retained. The add-on never sends a power off again by itself. The wait is kept in memory only: after an add-on restart Last write is `none yet` and the unit's own reports show whether it is on. Factory reset (2/32/3) has no frame in the code at all.

## Live control test (with Flynn, on the real unit)

Nothing important on the outputs during the test. One control at a time, from Home Assistant, watching the add-on log and the unit's screen. For each: the log line `write ok ... confirmed_in_ms`, the entity shows the new value, the unit's screen or app agrees, then set it back.

1. With `allow_writes` **off**: no switch/number/select/button entities; pressing nothing is possible; `mosquitto_pub -t ecoflow_reader/<slug>/set/ac_out -m OFF` changes nothing and logs nothing (not subscribed). Retain a `set` message, restart the add-on with writes on: it must not fire.
2. Turn `allow_writes` on. Low-risk first: beeper, screen brightness, screen auto, screen timeout, unit timeout, AC standby timeout.
3. Limits: charge limit, discharge limit, generator start and stop, backup reserve on and its level, AC always on and its minimum level (check the level is kept when only the switch changes, and the switch when only the level changes).
4. Charging: AC charging speed (try a value above the unit's maximum: refused), AC charging off and on, DC charging current, DC input mode (labels are the least certain: compare with the app).
5. Outputs (things on them will lose power): 12 V car output, X-Boost, AC output off and on. AC frequency: only if nothing is plugged in, and set it straight back.
6. Two quick commands in a row: the second is refused with `still waiting for the unit`.
7. **Power off, LAST**, with nothing important on any output: press the button; expect `write unknown ... not confirmed` within `write_timeout_s` (note `link_end` or `went silent`), the Wi-Fi link sensor OFF, the device unavailable. **Look at the unit's screen and outputs: only that shows it is off.** If the unit stays on, the log says MISMATCH: record it (the `00 00` argument is unverified) and do not try other values without a decision. Switch the unit back on by hand; the add-on reconnects by itself and Last write then says `NOT confirmed, the unit is on`, which is expected here.

## Dependencies

| crate | why |
|---|---|
| `rumqttc` (no default features) | MQTT client over plain TCP to the local broker; no TLS stack, no ring, no openssl. Same crate and settings as `eg4-reader`. |
| `serde_json` | options.json and the MQTT JSON payloads. Already used throughout the workspace. |

Nothing else: framing, CRCs, decoding and the TCP session are `std`. Threads rather than async because there is one TCP stream and one MQTT connection; a runtime would add a large dependency for nothing.

## Open points

- Meaning of PD byte 24 (`dc_out_state`), `ems_chg_amp` (130 A), the 9-byte EMS tail, the inverter DC input volts (85 V), the BMS tail and the 5 bytes before the cell count; none are published as entities.
- `ac_always_on_level` range, the `dc_input_mode` labels, and every scaling marked "unit shows 0 only" (Anderson, 12 V car and USB port values).
- Every control needs a live test.
