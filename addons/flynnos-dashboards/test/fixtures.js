/* Synthetic Home Assistant state for the card harness. No real data:
 * pack ids, names and values are made up, shaped like what the readers publish. */
export const NOW = Date.now();
const st = (id, state, attrs = {}) => ({ entity_id: id, state: String(state), attributes: attrs, last_changed: new Date(NOW - 3 * 3600e3).toISOString(), last_updated: new Date(NOW - 4e3).toISOString() });
export function states({ topo = false, down = false, dis = false, red = false, eg4gone = false, wangone = false, wanmissing = false, fo = '' } = {}) {
  const S = {}; const add = (id, state, a) => { S[id] = st(id, state, a); };
  const PACKS = [['aa01', 85, 7.8], ['bb02', 91, 7.1], ['cc03', 93, 6.4], ['dd04', 81, 8.3], ['ee05', 81, 8.1], ['ff06', 72, 9.0]];
  /* dis: the bank is discharging about 485 W at 91 % of ~30 kWh, so the runtime is a day or more (multi-day case) */
  if (dis) PACKS.forEach((pk, i) => { pk[1] = 91; pk[2] = -1.5 + (i - 2.5) * 0.002; });
  PACKS.forEach(([p, soc, a], i) => {
    const k = (n) => `sensor.pack_${p}_pack_${p}_${n}`;
    add(k('soc'), soc, { unit_of_measurement: '%', device_class: 'battery' }); add(k('current'), a, { unit_of_measurement: 'A' }); add(k('voltage'), (54.2 + i * 0.02).toFixed(2), { unit_of_measurement: 'V' });
    add(k('power'), (a * 54.2).toFixed(1), { unit_of_measurement: 'W' }); add(k('capacity'), 99, { unit_of_measurement: 'Ah' }); add(k('charge'), (soc * 0.99).toFixed(2), { unit_of_measurement: 'Ah' });
    add(k('num_cycles'), 205 + i * 3); const mean = 3.390 + i * 0.001; let lo = 9; let hi = 0;
    for (let c = 1; c <= 16; c++) { const v = mean + (((c * 7 + i * 5) % 5) - 2) * 0.0011; add(k('cell_volt_' + String(c).padStart(2, '0')), v.toFixed(3), { unit_of_measurement: 'V' }); lo = Math.min(lo, v); hi = Math.max(hi, v); }
    add(k('cell_volt_delta'), (hi - lo).toFixed(3), { unit_of_measurement: 'V' });
    for (let t = 1; t <= 6; t++) add(k('temperatures_' + t), (55 + i + t * 0.7).toFixed(1), { unit_of_measurement: '°F', device_class: 'temperature' });
    add(`binary_sensor.pack_${p}_pack_${p}_problem`, 'off', { device_class: 'problem' });
    add(`switch.pack_${p}_pack_${p}_charge`, 'on'); add(`switch.pack_${p}_pack_${p}_discharge`, 'on');
  });
  if (down) { add('sensor.pack_ff06_pack_ff06_soc', 'unavailable'); }
  [[1, 3900, 335, 11.6, 283, 1.4, 93.2], [2, 128, 121, 1.1, 0, 0.1, 80.6]].forEach(([n, pv, pvv, pva, out, _x, tf]) => {
    const p = `sensor.eg4_${n}_`;
    add(p + 'pv_power', pv, { unit_of_measurement: 'W' }); add(p + 'pv_voltage', pvv, { unit_of_measurement: 'V' }); add(p + 'pv_current', pva, { unit_of_measurement: 'A' });
    add(p + 'output_power', out, { unit_of_measurement: 'W' }); add(p + 'output_voltage', 117.5, { unit_of_measurement: 'V' }); add(p + 'battery_power', dis ? (n === 1 ? -420 : -65) : n === 1 ? 3300 : 110, { unit_of_measurement: 'W' });
    add(p + 'inverter_temperature', tf, { unit_of_measurement: '°F', device_class: 'temperature' }); add(p + 'working_mode', 'Off-Grid'); add(p + 'warning', 'Mains zero crossing lost'); add(p + 'fault', 'unknown');
    add(`binary_sensor.eg4_${n}_up`, 'on', { device_class: 'connectivity' }); add(`binary_sensor.eg4_${n}_fault_active`, 'off', { device_class: 'problem' });
  });
  const g = { 'sensor.arcade_cpu_usage': [23, '%'], 'sensor.arcade_memory_usage': [41, '%'], 'sensor.arcade_disk_usage': [64, '%'], 'sensor.arcade_cpu_thermal_0_temperature': [136, '°F'], 'sensor.arcade_cpu_load': [0.82, ''], 'sensor.arcade_eth0_rx': [4.1, 'Mbit/s'], 'sensor.arcade_eth0_tx': [33.8, 'Mbit/s'], 'sensor.arcade_memory_use': [13400, 'MiB'], 'sensor.arcade_memory_free': [19300, 'MiB'], 'sensor.arcade_disk_used': [1228, 'GiB'], 'sensor.arcade_disk_size': [1920, 'GiB'] };
  Object.entries(g).forEach(([id, [v, u]]) => add(id, v, { unit_of_measurement: u, friendly_name: id.replace('sensor.', '') }));
  add('sensor.arcade_uptime', new Date(NOW - 6.2 * 86400e3).toISOString(), { device_class: 'timestamp' });
  add('binary_sensor.eero_network_wan_up', 'on', { device_class: 'connectivity' });
  add('weather.home', 'sunny', { temperature: 61, temperature_unit: '°F', humidity: 40, cloud_coverage: 8, wind_speed: 6, wind_speed_unit: 'mph', attribution: 'Weather forecast from met.no, delivered by the Norwegian Meteorological Institute.' });
  add('sensor.sun_next_setting', new Date(new Date(NOW).setHours(17, 24, 0, 0)).toISOString(), { device_class: 'timestamp' }); add('sensor.sun_next_dawn', new Date(NOW + 6e4).toISOString(), { device_class: 'timestamp' });
  add('update.core_update', 'on', { friendly_name: 'Core update', latest_version: '2026.12.1', in_progress: false }); add('update.reader_update', 'off', { friendly_name: 'Reader update', in_progress: false });
  add('light.first_light', 'on', { friendly_name: 'First light' }); add('light.second_light', 'off', { friendly_name: 'Second light' });
  ['Camera A', 'Camera B', 'Camera C'].forEach((n, i) => add('camera.cam_' + 'abc'[i], 'idle', { friendly_name: n }));
  add('event.cam_a_motion', new Date(NOW - 20 * 60e3).toISOString(), { friendly_name: 'Camera A motion' }); add('event.cam_b_ding', new Date(NOW - 3 * 3600e3).toISOString(), { friendly_name: 'Camera B ding' });
  if (topo || red) {
    const nodes = [{ id: 'node:1', name: 'Node A', gateway: true, backhaul: 'ethernet', status: 'green', clients: 7 }, { id: 'node:2', name: 'Node B', gateway: false, backhaul: 'wireless', mesh_bars: 4, status: 'green', clients: 4 }, { id: 'node:3', name: 'Node C', gateway: false, backhaul: 'wireless', mesh_bars: 2, status: red ? 'red' : 'green', clients: 3 }];
    if (red) nodes.push({ id: 'node:4', name: 'Node D', gateway: false, backhaul: 'wireless', status: 'green', clients: 0 });
    const types = ['phone', 'laptop', 'tv', 'stick', 'echo', 'camera', 'light', 'server'];
    const clients = []; const edges = [];
    for (let i = 0; i < 14; i++) { const node = nodes[i % 3].id; const id = 'client:' + i; clients.push({ id, name: `Device ${i + 1}`, type: types[i % 8], connection: i % 7 === 0 ? 'wired' : 'wireless', node, ip: `192.0.2.${20 + i}`, maker: 'Maker ' + (i % 3) });
      edges.push({ from: id, to: node, kind: i % 7 === 0 ? 'ethernet' : 'wifi', signal_dbm: i % 7 === 0 ? undefined : -45 - i * 2.2, band: i % 2 ? '2.4 GHz' : '5 GHz', down_mbps: i % 5 === 0 ? 12 : 0.3 * i, up_mbps: 0.1 }); }
    /* red: node:3 is offline; backhaul edges are inferred like the real reader's; only some clients carry measured traffic */
    if (red) { nodes.slice(1).forEach((n) => edges.push({ from: n.id, to: 'node:1', kind: 'backhaul', inferred: true })); edges.forEach((e) => { if (e.from.startsWith('client:') && +e.from.slice(7) % 4 === 1) { delete e.down_mbps; delete e.up_mbps; } }); }
    add('sensor.eero_network_topology', clients.length, { nodes, clients, edges, friendly_name: 'Topology' });
  }
  /* a stopped reader: every entity it made stays in HA as unavailable */
  if (eg4gone) Object.keys(S).filter((k) => /\.eg4_/.test(k)).forEach((k) => { S[k].state = 'unavailable'; });
  if (wangone) S['binary_sensor.eero_network_wan_up'].state = 'unavailable';
  if (wanmissing) delete S['binary_sensor.eero_network_wan_up'];
  /* FlynnOS status export, ids as HA makes them from device "ARCADE FlynnOS" + entity name
   * (crates/flynnos-ha-export/src/entities.rs). fo = 'stale': one stale backup; 'dead': exporter gone,
   * 'unk': one problem flag is unknown, the rest are off. */
  if (fo) {
    [['flynnosd_problem', 'flynnosd problem'], ['sea_backup_stale', 'sea backup stale'], ['something_is_down', 'Something is down']].forEach(([id, name]) => {
      add(`binary_sensor.arcade_flynnos_${id}`, fo === 'dead' ? 'unavailable' : id !== 'sea_backup_stale' ? 'off' : fo === 'unk' ? 'unknown' : 'on', { device_class: 'problem', friendly_name: 'ARCADE FlynnOS ' + name });
    });
  }
  return S;
}
/* synthetic history: smooth shapes by entity kind */
/* late: the battery entities only have history from `late` ms before t1 (history starting mid-window),
 * and the CPU series has a 3 h hole, so charts must leave both empty instead of extrapolating. */
export function histSeries(id, t0, t1, opts = {}) {
  const out = []; const step = 5 * 60e3; const hr = (t) => { const d = new Date(t); return d.getHours() + d.getMinutes() / 60; };
  for (let t = t0; t <= t1; t += step) {
    let v; const h = hr(t);
    if (opts.late && /pack_/.test(id) && t < t1 - opts.late) continue;
    if (opts.late && /arcade_cpu_usage/.test(id) && t > t1 - 12 * 3600e3 && t < t1 - 9 * 3600e3) continue;
    if (/pv_power/.test(id)) { const k = /eg4_2/.test(id) ? 0.04 : 1; v = Math.max(0, Math.exp(-Math.pow((h - 12.3) / 2.6, 2)) * 4200 * k * (1 + 0.05 * Math.sin(t / 3e5))); if (h < 7.2 || h > 17.4) v = 0; }
    else if (/_power$/.test(id) && /pack_/.test(id)) { const sol = h > 8.5 && h < 16.5; v = sol ? 380 + 120 * Math.sin(t / 9e5) : -(110 + 60 * Math.sin(t / 7e5) + (Math.floor(t / 36e5) % 4 === 0 ? 220 : 0)); }
    else if (/_soc$/.test(id) && /pack_/.test(id)) { v = 55 + 30 * Math.max(0, Math.min(1, (h - 8.5) / 7)) - (h > 16.5 ? (h - 16.5) * 3 : 0) + (h < 8.5 ? 12 : 0); }
    else if (/arcade_cpu_usage/.test(id)) v = 25 + 8 * Math.sin(t / 8e5) + (Math.abs(t - (t1 - 1.2 * 3600e3)) < 6e5 ? 55 : 0);
    else if (/thermal/.test(id)) v = 125 + 5 * Math.sin(t / 9e5);
    else if (/^(binary_sensor)/.test(id)) v = (Math.abs(t - (t1 - 9 * 3600e3)) < 25 * 60e3) ? 'off' : 'on';
    else v = (id === 'sensor.arcade_cpu_usage' || /pack_.*_soc|eero|arcade/.test(id)) ? ((Math.abs(t - (t1 - 14 * 3600e3)) < 20 * 60e3) ? 'unavailable' : '1') : '1';
    out.push({ s: typeof v === 'number' ? v.toFixed(2) : v, lu: t / 1000 });
  }
  return out;
}
