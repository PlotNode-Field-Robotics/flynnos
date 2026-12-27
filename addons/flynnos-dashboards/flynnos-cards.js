/* FlynnOS Dashboards: custom Lovelace cards for Home Assistant.
 *
 * Vanilla web components, no build step, no dependencies, one file.
 * Why JavaScript: Home Assistant's frontend only loads JS cards (RULES R4,
 * "Rust first, other languages only when needed, and record why"). Why no
 * build chain: the file is the source, so what reviewers read is what runs.
 *
 * Cards (all prefixed flynnos-): header, buildings, energy, notices, weather,
 * cameras, favorites, power-flow, bank, pack, pack-grid, cell-map, inverter,
 * solar-today, history, gauge, vitals, status-tile, stat, panel,
 * network-map, device-table.
 *
 * Reads only. No card ever calls a service except `favorites` (tap to toggle
 * a light or switch the owner listed). Entity ids come from card config; the
 * defaults match this house (EG4 inverters, batmon packs, Glances, eero).
 * FlynnOS status export entities (arcade_flynnos_*: HA builds the id from the
 * device name "ARCADE FlynnOS") are picked up when present and never required.
 */
const VERSION = '0.3.9';
const BASE = (() => { try { return new URL('.', import.meta.url).href; } catch (e) { return '/local/flynnos/'; } })();

/* ---------- icons (same set as the approved mockups) ---------- */
const ICONS={
 sun:'<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.6 1.6M17.1 17.1l1.6 1.6M5.3 18.7l1.6-1.6M17.1 6.9l1.6-1.6"/>',
 panel:'<path d="M5 4h14l2 10H3z"/><path d="M4 9h16M9.5 4l-.8 10M14.5 4l.8 10M12 14v4M8 20h8"/>',
 inverter:'<rect x="4.5" y="3" width="15" height="18" rx="1.5"/><path d="M7.5 9.5c1.2-2.4 2.8-2.4 4 0s2.8 2.4 4 0"/><path d="M8 16h3M14 16h2"/>',
 battery:'<rect x="6.5" y="4.5" width="11" height="17" rx="1.5"/><path d="M10 2.5h4"/><path d="M12.8 8.5l-2.6 4.2h3.4l-2.6 4.3"/>',
 house:'<path d="M3 11.5L12 4l9 7.5"/><path d="M5.5 10v10h13V10"/><path d="M10 20v-5.5h4V20"/>',
 eco:'<rect x="3" y="7" width="18" height="13" rx="2"/><path d="M8 7V4.5h8V7"/><circle cx="12" cy="13.5" r="3"/><path d="M12 12v1.5"/>',
 pump:'<path d="M12 3.5s6 6.3 6 10.3a6 6 0 0 1-12 0c0-4 6-10.3 6-10.3z"/><path d="M9.5 14.5a2.5 2.5 0 0 0 2.5 2.5"/>',
 gate:'<path d="M3 21V5M21 21V5M3 9h18M3 16h18M7.5 9v7M12 9v7M16.5 9v7"/>',
 thermo:'<path d="M10 13.5V5a2 2 0 0 1 4 0v8.5a4 4 0 1 1-4 0z"/><path d="M12 9v6.5"/>',
 bolt:'<path d="M13 2.5L4.5 14h6.5l-1 7.5L18.5 10H12z"/>',
 cloud:'<path d="M7 18.5h10a4 4 0 0 0 .4-8 6 6 0 0 0-11.6 1.7A3.4 3.4 0 0 0 7 18.5z"/>',
 globe:'<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3.2 3.4 3.2 14.6 0 18M12 3c-3.2 3.4-3.2 14.6 0 18"/>',
 eero:'<rect x="4" y="4" width="16" height="16" rx="5.5"/><circle cx="12" cy="12" r="1.4"/>',
 laptop:'<rect x="5" y="5" width="14" height="10" rx="1"/><path d="M2.5 19h19"/>',
 server:'<rect x="4" y="3.5" width="16" height="7" rx="1"/><rect x="4" y="13.5" width="16" height="7" rx="1"/><path d="M7.5 7h.01M7.5 17h.01M11 7h5.5M11 17h5.5"/>',
 tv:'<rect x="3" y="4.5" width="18" height="12" rx="1"/><path d="M8.5 20.5h7M12 16.5v4"/>',
 stick:'<rect x="9" y="2.5" width="6" height="19" rx="2"/><path d="M12 6h.01"/>',
 echo:'<ellipse cx="12" cy="6" rx="5" ry="2"/><path d="M7 6v12c0 1.1 2.2 2 5 2s5-.9 5-2V6"/><path d="M9.5 15h5"/>',
 ring:'<rect x="7" y="2.5" width="10" height="19" rx="3"/><circle cx="12" cy="8.5" r="2.4"/><circle cx="12" cy="16" r="1.4"/>',
 bulb:'<path d="M9.5 18h5M10.5 21h3"/><path d="M12 3a6 6 0 0 0-3.6 10.8c.7.6.6 1.3.6 2.2h6c0-.9-.1-1.6.6-2.2A6 6 0 0 0 12 3z"/>',
 phone:'<rect x="7" y="2.5" width="10" height="19" rx="2"/><path d="M11 18.5h2"/>',
 chip:'<rect x="6" y="6" width="12" height="12" rx="1"/><rect x="9.5" y="9.5" width="5" height="5"/><path d="M9 3v3M15 3v3M9 18v3M15 18v3M3 9h3M3 15h3M18 9h3M18 15h3"/>',
 ha:'<path d="M3.5 11.5L12 4l8.5 7.5V20h-17z"/><circle cx="12" cy="11" r="1.4"/><circle cx="9" cy="15.5" r="1.2"/><circle cx="15" cy="14" r="1.2"/><path d="M12 12.4V20M9.8 16.4L12 18.2M14 14.8L12 16.5"/>',
 kvm:'<rect x="3" y="3.5" width="18" height="11" rx="1"/><path d="M7 20.5h10M12 14.5v6"/><path d="M7 9l2 1.5L7 12M11 12h4"/>',
 bt:'<path d="M7 7l10 10-5 4.5V2.5L17 7 7 17"/>',
 shield:'<path d="M12 3l7.5 3v5.5c0 4.6-3.2 8.3-7.5 9.5-4.3-1.2-7.5-4.9-7.5-9.5V6z"/><path d="M9 12l2 2 4-4"/>',
 bell:'<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 2h-15z"/><path d="M10 20.5a2 2 0 0 0 4 0"/>',
 motion:'<circle cx="13" cy="4.5" r="1.8"/><path d="M9 21l2.5-6 2.5 2.5V21M8 11.5l3-3.5 3 1.5 1.5 3 2.5 1M11 8l-1.5 5.5"/>',
 star:'<path d="M12 3.5l2.6 5.3 5.9.9-4.3 4.1 1 5.8L12 16.8l-5.2 2.8 1-5.8L3.5 9.7l5.9-.9z"/>',
 alert:'<path d="M12 3.5L21.5 20h-19z"/><path d="M12 10v4.5M12 17.3h.01"/>',
 info:'<circle cx="12" cy="12" r="9"/><path d="M12 11v5.5M12 7.7h.01"/>',
 wifi:'<path d="M2.5 9a14 14 0 0 1 19 0M5.5 12.5a9.5 9.5 0 0 1 13 0M8.6 15.8a5 5 0 0 1 6.8 0"/><circle cx="12" cy="19" r="1"/>',
 zigbee:'<path d="M5 5h14L5 19h14"/>',
 zwave:'<path d="M3 8l3 8 3-8 3 8 3-8M15 8h6l-6 8h6"/>',
 thread:'<circle cx="12" cy="12" r="9"/><path d="M12 21V9.5a2.5 2.5 0 1 1 2.5 2.5H8"/>',
 snow:'<path d="M12 3v18M4.2 7.5l15.6 9M4.2 16.5l15.6-9"/>',
 cpu:'<rect x="5" y="5" width="14" height="14" rx="1.5"/><path d="M9 2.5v2.5M15 2.5V5M9 19v2.5M15 19v2.5M2.5 9H5M2.5 15H5M19 9h2.5M19 15h2.5"/><path d="M9 9h6v6H9z"/>',
 disk:'<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="M3.5 14h17M7 16.5h.01M10 16.5h.01"/>',
 mem:'<rect x="2.5" y="7" width="19" height="10" rx="1"/><path d="M6 10v4M10 10v4M14 10v4M18 10v4M5 17v2.5M19 17v2.5"/>',
 barn:'<path d="M3 10l3-5h12l3 5"/><path d="M4 10v10.5h16V10"/><path d="M9 20.5v-6h6v6M9 14.5l6 6M15 14.5l-6 6"/>',
 caravan:'<path d="M2.5 16.5V8a2.5 2.5 0 0 1 2.5-2.5h11A4.5 4.5 0 0 1 20.5 10v6.5z"/><path d="M5.5 9h4v3.5h-4zM13 9h3.5v7.5"/><circle cx="8" cy="18" r="1.8"/><path d="M20.5 16.5h2"/>',
 shed:'<path d="M3 10.5L12 5l9 5.5"/><path d="M5 9.5v11h14v-11"/><path d="M9 20.5v-7h6v7"/>',
 light:'<path d="M9.5 18h5M10.5 21h3"/><path d="M12 3a6 6 0 0 0-3.6 10.8c.7.6.6 1.3.6 2.2h6c0-.9-.1-1.6.6-2.2A6 6 0 0 0 12 3z"/>',
 lock:'<rect x="5" y="10.5" width="14" height="10" rx="1.5"/><path d="M8 10.5V7.5a4 4 0 0 1 8 0v3"/>',
 cam:'<rect x="3" y="7" width="13" height="10" rx="1.5"/><path d="M16 10.5l5-3v9l-5-3"/>',
 water:'<path d="M12 3.5s6 6.3 6 10.3a6 6 0 0 1-12 0c0-4 6-10.3 6-10.3z"/>',
};

/* ---------- fonts (registered once on the page; @font-face does not work inside shadow roots) ---------- */
(function fonts() {
  if (document.getElementById('flynnos-fonts')) return;
  const f = (fam, w, file) => `@font-face{font-family:'${fam}';font-weight:${w};font-style:normal;font-display:swap;src:url('${BASE}fonts/${file}.woff2') format('woff2')}`;
  const s = document.createElement('style');
  s.id = 'flynnos-fonts';
  s.textContent = [f('Chakra Petch', 500, 'chakra-petch-500'), f('Chakra Petch', 600, 'chakra-petch-600'),
    f('IBM Plex Mono', 400, 'ibm-plex-mono-400'), f('IBM Plex Mono', 500, 'ibm-plex-mono-500'),
    f('IBM Plex Sans', 400, 'ibm-plex-sans-400'), f('IBM Plex Sans', 500, 'ibm-plex-sans-500')].join('');
  document.head.appendChild(s);
})();

/* ---------- small helpers ---------- */
const esc = (s) => String(s == null ? '' : s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const ico = (name, cls) => `<svg class="ico ${cls || ''}" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] || ''}</svg>`;
const S = (h, id) => (h && h.states ? h.states[id] : undefined);
const gone = (s) => !s || s.state === 'unavailable' || s.state === 'unknown' || s.state === '';
const N = (h, id) => { const s = S(h, id); if (gone(s)) return null; const v = parseFloat(s.state); return Number.isFinite(v) ? v : null; };
const sum = (a) => { const b = a.filter((x) => x != null); return b.length ? b.reduce((p, c) => p + c, 0) : null; };
const avg = (a) => { const b = a.filter((x) => x != null); return b.length ? b.reduce((p, c) => p + c, 0) / b.length : null; };
const f = (v, dp = 0) => (v == null || !Number.isFinite(v) ? '—' : v.toFixed(dp));
const sgn = (v, dp = 1) => (v == null ? '—' : (v > 0 ? '+' : '') + v.toFixed(dp));
/* watts to [text, unit] */
const pw = (w, signed) => {
  if (w == null) return ['—', 'W'];
  const a = Math.abs(w); const p = signed && w > 0 ? '+' : '';
  return a >= 1000 ? [p + (w / 1000).toFixed(2), 'kW'] : [p + Math.round(w), 'W'];
};
/* One shared clock formatter. HA's user setting hass.locale.time_format is '12', '24' or 'language'
   ('system' in older cores); 'language' follows the locale's own hour cycle (en-US = 12 h).
   Unknown or missing settings default to 12 h. Every printed time goes through fmtTime / fmtHour. */
let TIME12 = true; let TFKEY = null;
function setTimeFmt(h) {
  const tf = h && h.locale && h.locale.time_format;
  const key = tf + '|' + (h && h.locale && h.locale.language); if (key === TFKEY) return; TFKEY = key; /* hass arrives many times a second: only recompute on a settings change */
  if (tf === '24') { TIME12 = false; return; }
  if (tf === '12') { TIME12 = true; return; }
  if (tf === 'language' || tf === 'system') {
    try { const lg = tf === 'language' && h.locale.language ? h.locale.language : undefined; TIME12 = !!new Intl.DateTimeFormat(lg, { hour: 'numeric' }).resolvedOptions().hour12; } catch (e) { TIME12 = true; }
    return;
  }
  TIME12 = true;
}
const fmtTime = (d) => {
  const hh = d.getHours(); const mm = String(d.getMinutes()).padStart(2, '0');
  return TIME12 ? `${hh % 12 || 12}:${mm} ${hh < 12 ? 'AM' : 'PM'}` : `${String(hh).padStart(2, '0')}:${mm}`;
};
const fmtHour = (hh) => (TIME12 ? `${hh % 12 || 12} ${hh % 24 < 12 ? 'AM' : 'PM'}` : String(hh).padStart(2, '0'));
const hhmm = fmtTime;
const ago = (iso, now = Date.now()) => {
  const s = Math.max(0, (now - new Date(iso).getTime()) / 1000);
  if (!Number.isFinite(s)) return '—';
  if (s < 20) return 'now';
  if (s < 90) return Math.round(s) + ' s';
  if (s < 5400) return Math.round(s / 60) + ' m';
  if (s < 129600) return Math.round(s / 3600) + ' h';
  return Math.round(s / 86400) + ' d';
};
const DAYN = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const LONG_H = 168; /* beyond 7 days a projected time is not meaningful */
/* Day label for a projected time: '' when it is today, 'tomorrow', or a weekday. */
function dayOf(at, now = Date.now()) {
  const a = new Date(at); a.setHours(0, 0, 0, 0); const b = new Date(now); b.setHours(0, 0, 0, 0);
  const diff = Math.round((a - b) / 86400e3);
  return diff <= 0 ? '' : diff === 1 ? 'tomorrow' : DAYN[new Date(at).getDay()];
}
/* Plain-text projected time: '3:30 PM', 'tomorrow 3:30 PM', 'Wed 3:30 PM', or '> 7 days'. */
function whenAt(at, hrs, now = Date.now()) {
  if (hrs > LONG_H) return '> 7 days';
  const dy = dayOf(at, now); return (dy ? dy + ' ' : '') + hhmm(new Date(at));
}
/* Same, as card markup: the day sits above the time so the big number stays narrow. */
const whenHtml = (at, hrs) => (hrs > LONG_H ? '> 7 days' : `${dayOf(at) ? `<span class="wd">${dayOf(at)}</span>` : ''}${hhmm(new Date(at))}`);
/* 'in 40 m', 'in 1 h 30 m', 'in 22 h', 'in 3.5 d' (null when beyond the cap) */
function inDur(hrs) {
  if (hrs > LONG_H) return null;
  if (hrs < 10) return 'in ' + dur(hrs);
  if (hrs < 48) return `in ${Math.round(hrs)} h`;
  return `in ${(hrs / 24).toFixed(1)} d`;
}
const dur = (h) => { const m = Math.round(h * 60); return m >= 60 ? `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, '0')} m` : `${m} m`; };
/* temperature in the house unit system (entity unit -> HA's configured unit) */
function temp(h, id) {
  const s = S(h, id); if (gone(s)) return { v: null, u: '' };
  let v = parseFloat(s.state); if (!Number.isFinite(v)) return { v: null, u: '' };
  const from = (s.attributes && s.attributes.unit_of_measurement) || '°C';
  const to = (h.config && h.config.unit_system && h.config.unit_system.temperature) || from;
  return convT(v, from, to);
}
function convT(v, from, to) {
  if (from === to) return { v, u: to };
  if (from === '°F' && to === '°C') return { v: (v - 32) * 5 / 9, u: to };
  if (from === '°C' && to === '°F') return { v: v * 9 / 5 + 32, u: to };
  return { v, u: from };
}
const tunit = (h) => (h && h.config && h.config.unit_system && h.config.unit_system.temperature) || '°C';
const ent = (cfg, key, def) => (cfg[key] === undefined ? def : cfg[key]);

/* ---------- house model: where this house's data lives (all overridable) ---------- */
const INV = (n) => ({ pre: `sensor.eg4_${n}_`, up: `binary_sensor.eg4_${n}_up` });
/* memoised per states object: HA replaces hass.states on every change, so every card shares one scan per update */
const PACKS = new WeakMap();
function packIds(h, cfg) {
  if (cfg && Array.isArray(cfg.packs) && cfg.packs.length) return cfg.packs;
  const hit = h.states && PACKS.get(h.states); if (hit) return hit;
  const out = [];
  for (const k in h.states) { if (!k.startsWith('sensor.pack_')) continue; const m = /^sensor\.pack_([0-9a-f]+)_pack_\1_soc$/.exec(k); if (m) out.push(m[1]); }
  out.sort(); if (h.states) PACKS.set(h.states, out);
  return out;
}
const pk = (h, p, k) => N(h, `sensor.pack_${p}_pack_${p}_${k}`);
const pkS = (h, p, k) => S(h, `sensor.pack_${p}_pack_${p}_${k}`);
const pkId = (p, k) => `sensor.pack_${p}_pack_${p}_${k}`;
const short = (p) => p.slice(-4).toUpperCase().replace(/(..)(..)/, '$1:$2');

/* Bank model: capacity-weighted SOC, power and current from the packs; falls
 * back to the inverters' battery power when no pack reports. */
function bankModel(h, cfg) {
  const ps = packIds(h, cfg);
  const rows = ps.map((p) => ({ p, soc: pk(h, p, 'soc'), cap: pk(h, p, 'capacity'), ah: pk(h, p, 'charge'), v: pk(h, p, 'voltage'), a: pk(h, p, 'current'), w: pk(h, p, 'power'), cyc: pk(h, p, 'num_cycles'), delta: pk(h, p, 'cell_volt_delta') }));
  const ok = rows.filter((r) => r.soc != null);
  const cap = sum(ok.map((r) => r.cap)); const ah = sum(ok.map((r) => r.ah));
  const soc = cap > 0 && ah != null ? clamp(ah / cap * 100, 0, 100) : avg(ok.map((r) => r.soc));
  let w = sum(ok.map((r) => r.w)); let wsrc = 'packs';
  if (w == null) { w = sum([1, 2].map((n) => N(h, INV(n).pre + 'battery_power'))); wsrc = 'inverters'; }
  const a = sum(ok.map((r) => r.a));
  const v = avg(ok.map((r) => r.v));
  const nom = cfg.nominal_v || 51.2; const floor = cfg.floor_pct == null ? 20 : cfg.floor_pct;
  const kwh = ah != null ? ah * nom / 1000 : null; const kwhCap = cap != null ? cap * nom / 1000 : null;
  const I = a != null ? a : (v ? (w || 0) / v : null);
  let full = null; let lasts = null;
  if (cap && ah != null && I != null) {
    if (I > 0.5 && soc < 99.5) { const hrs = (cap - ah) / I; full = { hrs, at: new Date(Date.now() + hrs * 3600e3), ah: cap - ah, a: I }; }
    else if (I < -0.5) { const hrs = Math.max(0, (ah - cap * floor / 100) / -I); lasts = { hrs, at: new Date(Date.now() + hrs * 3600e3), floor }; }
  }
  const socs = ok.map((r) => r.soc);
  const rate = cap && I != null ? I / cap * 100 : null; /* % per hour */
  return { rows, ok, n: ps.length, nok: ok.length, cap, ah, soc, w, wsrc, a, v, kwh, kwhCap, full, lasts, floor, rate,
    lo: socs.length ? Math.min(...socs) : null, hi: socs.length ? Math.max(...socs) : null, I };
}
/* Inverter + flow model */
function invModel(h, n, cfg) {
  const p = (cfg && cfg[`inv${n}`] && cfg[`inv${n}`].prefix) || INV(n).pre;
  const up = (cfg && cfg[`inv${n}`] && cfg[`inv${n}`].up) || INV(n).up;
  const t = temp(h, p + 'inverter_temperature');
  const upS = S(h, up);
  return { n, p, pv: N(h, p + 'pv_power'), pvV: N(h, p + 'pv_voltage'), pvA: N(h, p + 'pv_current'), out: N(h, p + 'output_power'),
    outV: N(h, p + 'output_voltage'), bat: N(h, p + 'battery_power'), batV: N(h, p + 'battery_voltage'), temp: t, load: N(h, p + 'load'),
    mode: (S(h, p + 'working_mode') || {}).state, warn: (S(h, p + 'warning') || {}).state, fault: (S(h, p + 'fault') || {}).state,
    faultOn: (S(h, p + 'fault_active') || S(h, 'binary_sensor.eg4_' + n + '_fault_active') || {}).state === 'on',
    up: upS ? (upS.state === 'on' ? true : upS.state === 'off' ? false : null) : null, present: !gone(S(h, p + 'pv_power')) || !gone(S(h, p + 'output_power')) };
}
const quiet = (w) => !w || ['none', 'unknown', 'unavailable', 'ok', 'normal', ''].includes(String(w).toLowerCase());

/* ---------- notices: derived from real entities only ---------- */
/* HA ids of the status export start arcade_flynnos_; reader entities start flynnos_. */
/* the eero reader's WAN entity, named by Home Assistant from its device "eero Network" + "WAN up" */
const WAN_ID = 'binary_sensor.eero_network_wan_up';
const FLYNNOS_ID = /^(binary_sensor|sensor)\.(arcade_)?flynnos_/;
/* the export's (and readers') own problem flags: on = problem, off = fine, anything else = not known */
const flynnosProblems = (h) => Object.keys(h.states).filter((k) => k.startsWith('binary_sensor.') && FLYNNOS_ID.test(k) && (h.states[k].attributes || {}).device_class === 'problem');
const flynnosName = (h, k) => ((h.states[k].attributes || {}).friendly_name || k).replace(/^(ARCADE )?FlynnOS /i, '');
function notices(h, cfg) {
  const out = []; const T = cfg || {};
  for (const n of [1, 2]) {
    const m = invModel(h, n, T); const upS = S(h, (T[`inv${n}`] && T[`inv${n}`].up) || INV(n).up);
    /* skip only an inverter HA has no entities for; unavailable ones (reader stopped) are news */
    if (!upS && !S(h, m.p + 'pv_power') && !S(h, m.p + 'output_power')) continue;
    if (m.up === false) out.push({ lvl: 'warn', t: `EG4 ${n} not reporting`, s: 'Inverter reader says it is down', cat: 'power' });
    else if (!m.present || (upS && m.up == null)) out.push({ lvl: 'warn', t: `EG4 ${n} not reporting`, s: 'Its sensors are unavailable or unknown', cat: 'power' });
    if (m.faultOn) out.push({ lvl: 'bad', t: `EG4 ${n} fault`, s: String(m.fault), cat: 'power' });
    if (!quiet(m.warn)) out.push({ lvl: 'info', t: `EG4 ${n}: ${m.warn}`, s: 'Inverter warning code', cat: 'power' });
  }
  const b = bankModel(h, T);
  if (b.n && b.nok < b.n) out.push({ lvl: 'warn', t: `${b.n - b.nok} of ${b.n} packs not reporting`, s: 'Battery reader shows them unavailable (one BLE client per BMS)', cat: 'battery' });
  if (b.lo != null) {
    const sp = b.hi - b.lo; const wn = T.spread_warn || 30; const nt = T.spread_notice || 15;
    if (sp >= nt) {
      const lo = b.ok.find((r) => r.soc === b.lo); const hi = b.ok.find((r) => r.soc === b.hi);
      out.push({ lvl: sp >= wn ? 'warn' : 'info', t: `Pack SOC spread ${f(b.lo)}–${f(b.hi)}%`, s: `${f(sp)} pts between ${short(lo.p)} and ${short(hi.p)}. Notice at ${nt} pts, warning at ${wn}.`, cat: 'battery' });
    }
  }
  for (const r of b.rows) {
    const pr = S(h, `binary_sensor.pack_${r.p}_pack_${r.p}_problem`);
    if (pr && pr.state === 'on') out.push({ lvl: 'bad', t: `Pack ${short(r.p)} reports a problem`, s: 'BMS protection or fault flag is set', cat: 'battery' });
    if (r.delta != null && r.delta * 1000 >= (T.cell_warn_mv || 40)) out.push({ lvl: 'warn', t: `Pack ${short(r.p)} cell spread ${Math.round(r.delta * 1000)} mV`, s: 'Cells are drifting apart', cat: 'battery' });
  }
  const cpu = N(h, 'sensor.arcade_cpu_usage'); if (cpu != null && cpu > 90) out.push({ lvl: 'warn', t: `ARCADE CPU at ${Math.round(cpu)}%`, s: 'Sustained load', cat: 'system' });
  const dk = N(h, 'sensor.arcade_disk_usage'); if (dk != null && dk > 85) out.push({ lvl: 'warn', t: `ARCADE disk ${Math.round(dk)}% full`, s: 'Free space is getting low', cat: 'system' });
  for (const k in h.states) {
    if (k.startsWith('update.') && h.states[k].state === 'on') out.push({ lvl: 'info', t: `Update: ${(h.states[k].attributes || {}).friendly_name || k}`, s: ((h.states[k].attributes || {}).latest_version ? 'Available: ' + h.states[k].attributes.latest_version : 'Available'), cat: 'system' });
  }
  const fo = flynnosProblems(h);
  fo.filter((k) => h.states[k].state === 'on').forEach((k) => out.push({ lvl: 'warn', t: (h.states[k].attributes || {}).friendly_name || k, s: 'FlynnOS status export', cat: 'system' }));
  const dead = fo.filter((k) => h.states[k].state === 'unavailable');
  if (dead.length) out.push({ lvl: 'warn', t: 'FlynnOS status not reporting', s: `Unavailable: ${dead.map((k) => flynnosName(h, k)).join(', ')}`, cat: 'system' });
  const unk = fo.filter((k) => h.states[k].state !== 'on' && h.states[k].state !== 'off' && h.states[k].state !== 'unavailable');
  if (unk.length) out.push({ lvl: 'warn', t: 'FlynnOS status partly unknown', s: `Unknown: ${unk.map((k) => flynnosName(h, k)).join(', ')}`, cat: 'system' });
  const w = S(h, WAN_ID); if (w && w.state === 'off') out.push({ lvl: 'bad', t: 'Internet (eero WAN) is down', s: 'The house runs offline until it returns', cat: 'network' });
  if (gone(w)) out.push({ lvl: 'warn', t: 'Internet (eero WAN) status unknown', s: w ? 'The eero WAN sensor is not reporting' : 'There is no eero WAN sensor', cat: 'network' });
  const eh = eeroHealth(h); if (eh) eh.bad.forEach((n) => out.push({ lvl: 'warn', t: `eero ${n.name} is ${n.tag.toLowerCase()}`, s: `${eh.online} of ${eh.total} eeros online; its devices show as last seen`, cat: 'network' }));
  const rank = { bad: 0, warn: 1, info: 2 };
  return out.sort((a, c) => rank[a.lvl] - rank[c.lvl]);
}

/* ---------- history: Home Assistant websocket, cached and incremental ----------
 * One cache entry per entity set. The first call fetches the whole window;
 * later calls fetch only what changed since the last fetch and append it, so a
 * 24 h chart costs the recorder (SQLite on the Yellow's eMMC) a few rows per
 * refresh instead of the whole day. Calls within 60 s share one result. */
const HC = new Map();
const histWS = (h, ids, a, b, first) => Promise.resolve(h.callWS({ type: 'history/history_during_period', start_time: new Date(a).toISOString(), end_time: new Date(b).toISOString(),
  entity_ids: ids, include_start_time_state: first, significant_changes_only: false, minimal_response: true, no_attributes: true }));
function history(h, ids, startMs, endMs) {
  const key = ids.join(',');
  const e = HC.get(key);
  if (e && e.p && Date.now() - e.t < 60000 && e.from <= startMs) return e.p;
  const fresh = !e || !e.data || e.from > startMs || endMs - e.to > 6 * 3600e3;
  const a = fresh ? startMs : e.to;
  const p = histWS(h, ids, a, endMs, fresh).then((r) => {
    r = r || {}; const data = fresh ? {} : e.data;
    for (const id of ids) {
      const add = (r[id] || []).filter((x) => x && (x.lu != null || x.last_updated));
      let arr = (data[id] || []).concat(add);
      /* keep the last point at or before the window start (it is the start state) */
      const t = (x) => (x.lu != null ? x.lu * 1000 : Date.parse(x.last_updated));
      let k = 0; while (k + 1 < arr.length && t(arr[k + 1]) <= startMs) k++;
      if (k) arr = arr.slice(k);
      data[id] = arr;
    }
    HC.set(key, { from: startMs, to: endMs, data, t: Date.now(), p });
    return data;
  }).catch(() => { if (HC.get(key) && HC.get(key).p === p) HC.delete(key); return e && e.data ? e.data : {}; });
  HC.set(key, { ...(e || {}), t: Date.now(), p, from: e && e.data ? e.from : startMs });
  return p;
}
const pts = (arr) => (arr || []).map((e) => ({ t: (e.lu != null ? e.lu * 1000 : e.last_updated ? Date.parse(e.last_updated) : null), v: e.s != null ? e.s : e.state })).filter((e) => e.t != null);
/* last-value-hold resample to `n` buckets between t0 and t1 */
function resample(points, t0, t1, n, maxGap = Infinity) {
  const out = new Array(n).fill(null); const dt = (t1 - t0) / n; let i = 0; let cur = null; let curT = null;
  for (let b = 0; b < n; b++) {
    const end = t0 + (b + 1) * dt;
    while (i < points.length && points[i].t < end) { cur = points[i].v; curT = points[i].t; i++; }
    /* null before the first real point, and after `maxGap` ms with no new point: never extrapolate */
    out[b] = cur != null && (maxGap === Infinity || t0 + b * dt - curT <= maxGap) ? cur : null;
  }
  return out;
}
/* HA only writes a history row when a value changes, so a healthy steady sensor has no recent row. The current
   state's last_reported (falls back to last_updated) proves it was still reporting: add it as a closing point. */
function withTail(points, st, now = Date.now()) {
  if (!st || gone(st)) return points;
  const lr = Date.parse(st.last_reported || st.last_updated || '');
  const lastT = points.length ? points[points.length - 1].t : -Infinity;
  return Number.isFinite(lr) && lr > lastT && lr <= now + 5000 ? points.concat([{ t: lr, v: st.state }]) : points;
}
/* index ranges [a, b] of consecutive non-null values; charts draw one segment per range */
function runs(a) { const r = []; let s0 = null; a.forEach((v, i) => { if (v != null) { if (s0 == null) s0 = i; } else if (s0 != null) { r.push([s0, i - 1]); s0 = null; } }); if (s0 != null) r.push([s0, a.length - 1]); return r; }
const pathOf = (a, X, Y) => runs(a).map(([p, q]) => a.slice(p, q + 1).map((v, k) => (k ? 'L' : 'M') + X(p + k).toFixed(1) + ',' + Y(v).toFixed(1)).join('')).join('');
const areaOf = (a, X, Y, y0) => runs(a).map(([p, q]) => a.slice(p, q + 1).map((v, k) => (k ? 'L' : 'M') + X(p + k).toFixed(1) + ',' + Y(v).toFixed(1)).join('') + `L${X(q).toFixed(1)},${y0}L${X(p).toFixed(1)},${y0}Z`).join('');
const numv = (v) => { if (v == null || v === 'unavailable' || v === 'unknown') return null; const x = parseFloat(v); return Number.isFinite(x) ? x : null; };

/* ---------- svg building blocks ---------- */
function ring(cx, cy, r, pct, col, w = 5, ticks = 40, glow = true) {
  const c = 2 * Math.PI * r; const p = clamp(pct == null ? 0 : pct, 0, 100);
  let s = `<circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${col}" stroke-opacity=".14" stroke-width="${w}"/>
 <circle cx="${cx}" cy="${cy}" r="${r}" fill="none" stroke="${col}" stroke-width="${w}" stroke-dasharray="${c * p / 100} ${c}" transform="rotate(-90 ${cx} ${cy})"${glow ? ' filter="url(#glow)"' : ''}/>`;
  for (let i = 0; i < ticks; i++) {
    const a = i / ticks * 2 * Math.PI; const r1 = r + w / 2 + 3; const r2 = r1 + (i % 5 ? 2 : 4);
    s += `<line x1="${cx + Math.sin(a) * r1}" y1="${cy - Math.cos(a) * r1}" x2="${cx + Math.sin(a) * r2}" y2="${cy - Math.cos(a) * r2}" stroke="${col}" stroke-opacity="${i / ticks < p / 100 ? 0.55 : 0.1}"/>`;
  }
  return s;
}
const GLOW = `<filter id="glow" filterUnits="userSpaceOnUse" x="-40" y="-40" width="1400" height="1400"><feGaussianBlur stdDeviation="2.4" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>
<filter id="glowS" x="-20%" y="-50%" width="140%" height="200%"><feGaussianBlur stdDeviation="5" result="b"/><feComponentTransfer in="b" result="b2"><feFuncA type="linear" slope=".55"/></feComponentTransfer><feMerge><feMergeNode in="b2"/><feMergeNode in="SourceGraphic"/></feMerge></filter>`;
const COL = { amber: '#ffc247', cyan: '#39e6f0', ember: '#ff7a1a', bone: '#e8e4d8', eco: '#7fb8c0', mute: '#5f727d', dim: '#a3b5bf', danger: '#ff4d4d' };

/* ---------- shared CSS (the mockups' base.css, scoped to a card) ---------- */
const CSS = `
:host{display:block;container-type:inline-size;
 --void:var(--fo-void,#07090c);--panel:var(--fo-panel,#0b1015);--deep:#050709;--graphite:#1e2c36;
 --cyan:var(--fo-cyan,#39e6f0);--amber:var(--fo-amber,#ffc247);--ember:var(--fo-ember,#ff7a1a);--danger:var(--fo-danger,#ff4d4d);
 --bone:#e8e4d8;--soft:#c9c4b6;--dim:#a3b5bf;--mute:#5f727d;--faint:#33444f;--line:rgba(57,230,240,.20);--line-2:rgba(57,230,240,.10);
 --display:var(--fo-font-display,'Chakra Petch','Rajdhani','Arial Narrow',system-ui,sans-serif);
 --mono:var(--fo-font-mono,'IBM Plex Mono',ui-monospace,Menlo,Consolas,monospace);
 --sans:var(--fo-font-sans,'IBM Plex Sans',system-ui,-apple-system,'Segoe UI',sans-serif);
 color:var(--bone);font:14px/1.45 var(--sans);-webkit-font-smoothing:antialiased}
*{box-sizing:border-box;margin:0;padding:0}
.panel{position:relative;background:linear-gradient(180deg,rgba(13,19,25,.94),rgba(9,13,17,.94));border:1px solid var(--line);padding:16px 18px;--acc:var(--cyan);height:100%}
.panel::before,.panel::after{content:"";position:absolute;width:10px;height:10px;border:1px solid var(--acc);pointer-events:none;opacity:.9}
.panel::before{top:-1px;left:-1px;border-right:0;border-bottom:0}
.panel::after{bottom:-1px;right:-1px;border-left:0;border-top:0}
.panel.amber{--acc:var(--amber);border-color:rgba(255,194,71,.22)}
.panel.ember{--acc:var(--ember);border-color:rgba(255,122,26,.25)}
.panel.ghost{border-style:dashed;border-color:var(--faint);background:rgba(10,15,20,.5)}
.panel.ghost::before,.panel.ghost::after{display:none}
.bare{background:none;border:0;padding:0}.bare::before,.bare::after{display:none}
.ph{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-bottom:14px;flex-wrap:wrap}
.ph .chips{display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end}
.lbl{font:500 10.5px/1.2 var(--mono);letter-spacing:.2em;text-transform:uppercase;color:var(--dim)}
.lbl em{font-style:normal;color:var(--acc,var(--cyan));margin-right:8px;opacity:.9}
.lbl.sm{font-size:9.5px;letter-spacing:.16em;color:var(--mute)}
.num{font-family:var(--display);font-weight:600;font-variant-numeric:tabular-nums;letter-spacing:.01em;line-height:1}
.unit{font:500 11px/1 var(--mono);color:var(--dim);letter-spacing:.08em;margin-left:3px}
.wd{display:block;font:500 10px/1 var(--mono);letter-spacing:.14em;text-transform:uppercase;color:var(--dim);margin-bottom:6px}
.glow-c{color:var(--cyan);text-shadow:0 0 14px rgba(57,230,240,.45)}
.glow-a{color:var(--amber);text-shadow:0 0 14px rgba(255,194,71,.4)}
.glow-e{color:var(--ember);text-shadow:0 0 14px rgba(255,122,26,.45)}
.c-cyan{color:var(--cyan)}.c-amber{color:var(--amber)}.c-ember{color:var(--ember)}.c-danger{color:var(--danger)}.c-dim{color:var(--dim)}.c-mute{color:var(--mute)}.c-soft{color:var(--soft)}
.na{color:var(--mute)!important;text-shadow:none!important}
.chip{display:inline-flex;align-items:center;gap:6px;font:500 10px/1 var(--mono);letter-spacing:.14em;text-transform:uppercase;padding:5px 8px;border:1px solid var(--line);color:var(--cyan);background:rgba(57,230,240,.05);white-space:nowrap}
.chip.warn{color:var(--amber);border-color:rgba(255,194,71,.35);background:rgba(255,194,71,.06)}
.chip.bad{color:var(--danger);border-color:rgba(255,77,77,.4);background:rgba(255,77,77,.07)}
.chip.ember{color:var(--ember);border-color:rgba(255,122,26,.4);background:rgba(255,122,26,.07)}
.chip.mute{color:var(--mute);border-color:var(--faint);background:transparent}
.chip.info{color:var(--dim);border-color:rgba(163,181,191,.25);background:rgba(163,181,191,.05)}
.chip svg{width:12px;height:12px}
.dot{display:inline-block;width:8px;height:8px;border-radius:50%;background:var(--cyan);box-shadow:0 0 0 2px rgba(57,230,240,.12),0 0 10px rgba(57,230,240,.7);flex:none}
.dot.sm{width:6px;height:6px}
.dot.warn{background:var(--amber);box-shadow:0 0 0 2px rgba(255,194,71,.12),0 0 10px rgba(255,194,71,.6)}
.dot.bad{background:var(--danger);box-shadow:0 0 0 2px rgba(255,77,77,.15),0 0 10px rgba(255,77,77,.7);animation:pulse 1.6s infinite}
.dot.upd{background:#8aa8ff;box-shadow:0 0 0 2px rgba(138,168,255,.15),0 0 10px rgba(138,168,255,.7);animation:blink 1.2s infinite}
.dot.off{background:var(--faint);box-shadow:none}
@keyframes blink{0%,100%{opacity:1}50%{opacity:.25}}
@keyframes pulse{0%{box-shadow:0 0 0 0 rgba(255,77,77,.6),0 0 10px rgba(255,77,77,.7)}70%{box-shadow:0 0 0 8px rgba(255,77,77,0),0 0 10px rgba(255,77,77,.7)}100%{box-shadow:0 0 0 0 rgba(255,77,77,0),0 0 10px rgba(255,77,77,.7)}}
.ico{width:18px;height:18px;fill:none;stroke:currentColor;stroke-width:1.5;stroke-linecap:round;stroke-linejoin:round;flex:none}
.bar{height:6px;background:rgba(30,44,54,.7);position:relative;overflow:hidden}
.bar>i{position:absolute;left:0;top:0;bottom:0;background:var(--cyan);box-shadow:0 0 10px rgba(57,230,240,.6)}
svg text{font-family:var(--mono)}
.sub{font:500 9.5px/1.35 var(--mono);color:var(--mute);letter-spacing:.06em}
.note{font:500 10px/1.5 var(--mono);color:var(--mute);letter-spacing:.1em;text-transform:uppercase}
.empty{display:grid;place-items:center;text-align:center;gap:6px;padding:18px 8px;color:var(--mute);font:500 10.5px/1.5 var(--mono);letter-spacing:.14em;text-transform:uppercase}
.kvgrid{display:grid;grid-template-columns:repeat(3,1fr);border:1px solid var(--line-2)}
.kv{padding:14px 16px;border-right:1px solid var(--line-2);border-bottom:1px solid var(--line-2);min-width:0}
.kv .num{font-size:26px;margin-top:8px;display:block}
.kv small{display:block;margin-top:6px;font:500 9.5px var(--mono);letter-spacing:.1em;color:var(--mute);text-transform:uppercase}
@media (prefers-reduced-motion:reduce){*,*::before,*::after{animation:none!important;transition:none!important}}
`;

/* iPhone scroll: WebKit has no scroll anchoring, so a card that is redrawn while the page moves can throw
 * the page back up. Cards wait until the finger and the page are still, and keep their height while redrawn. */
let MOVED = 0;
['scroll', 'touchmove', 'wheel'].forEach((e) => window.addEventListener(e, () => { MOVED = Date.now(); }, { passive: true, capture: true }));
const STILL_MS = 350;

/* ---------- base class ---------- */
class FO extends HTMLElement {
  constructor() { super(); this.attachShadow({ mode: 'open' }); this._cfg = {}; this._sig = null; this._ready = false; this._x = ''; }
  setConfig(c) {
    if (!c || typeof c !== 'object') throw new Error('flynnos: card config missing');
    this._cfg = { ...(this.constructor.defaults || {}), ...c }; this._sig = null; this._ready = true;
    if (this._hass) this._paint();
  }
  /* Repaint only when a watched entity's state changes, at most once per
   * PAINT_MS (trailing edge, so the last value always shows), and never while
   * the card is detached (HA detaches cards of views that are not shown). */
  set hass(h) {
    this._hass = h; setTimeFmt(h); if (!this._ready) return;
    const s = (TIME12 ? 'h12|' : 'h24|') + this.ids(h, this._cfg).map((i) => { const e = h.states[i]; return e ? e.state : '-'; }).join('|') + (this.sigx ? this.sigx(h, this._cfg) : '') + this._x;
    if (s !== this._sig) { this._sig = s; this._schedule(); }
  }
  get hass() { return this._hass; }
  ids() { return []; }
  getCardSize() { return 4; }
  getGridOptions() { return { columns: 'full' }; }
  connectedCallback() { if (this.onConnect) this.onConnect(); if (this._dirty && this._hass) this._paint(); }
  disconnectedCallback() { clearInterval(this._timer); clearTimeout(this._pt); this._pt = null; if (this.onDisconnect) this.onDisconnect(); }
  repaint(x) { this._x = x; this._sig = null; if (this._hass) this._paint(); }
  _schedule() {
    if (!this.isConnected) { this._dirty = true; return; }
    if (this._pt) return;
    const wait = (this._last || 0) + PAINT_MS - Date.now();
    if (wait <= 0) this._paint(); else this._pt = setTimeout(() => { this._pt = null; this._paint(); }, wait);
  }
  _paint() {
    if (!this._hass) return;
    if (!this.isConnected) { this._dirty = true; return; }
    if (this._pt) { clearTimeout(this._pt); this._pt = null; }
    const still = STILL_MS - (Date.now() - MOVED);
    if (this._html && still > 0) { this._pt = setTimeout(() => { this._pt = null; this._paint(); }, still); return; }
    this._dirty = false; this._last = Date.now();
    try {
      const html = `<style>${CSS}${this.constructor.css || ''}</style>${this.render(this._hass, this._cfg)}`;
      if (html === this._html && this.shadowRoot.firstChild) return;
      const tall = this.offsetHeight;
      if (tall) { this.style.minHeight = tall + 'px'; clearTimeout(this._hold); this._hold = setTimeout(() => { this.style.minHeight = ''; }, 700); }
      this._html = html; this.shadowRoot.innerHTML = html;
      if (this.afterPaint) this.afterPaint(this._hass, this._cfg);
    } catch (e) {
      console.error('flynnos card error', this.localName, e); this._html = '';
      this.shadowRoot.innerHTML = `<style>${CSS}</style><section class="panel ember"><div class="empty">${esc(this.localName)}: ${esc(e.message)}</div></section>`;
    }
  }
  /* the shared frame: cut corners, header code like PWR·01 */
  frame(inner, o = {}) {
    const c = this._cfg; if (c.frame === false) return inner;
    const code = o.code || c.code; const title = o.title !== undefined ? o.title : c.title;
    const chips = o.chips || '';
    const head = code || title || chips ? `<div class="ph"><div class="lbl">${code ? `<em>${esc(code)}</em>` : ''}${esc(title || '')}</div><div class="chips">${chips}</div></div>` : '';
    return `<section class="panel ${o.cls || ''}">${head}${inner}</section>`;
  }
}
const PAINT_MS = 2000;
const define = (name, cls) => { if (!customElements.get(name)) customElements.define(name, cls); };
const REG = [];
const reg = (name, cls, desc) => { define(name, cls); REG.push({ type: name.replace('flynnos-', ''), name, description: desc }); };

/* cached async loader for a card: returns the cached value (undefined while loading) */
FO.prototype.need = function (key, fn, ttl = 120000) {
  const c = this._ld || (this._ld = {}); const now = Date.now(); const e = c[key];
  if (e && (e.busy || now - e.t < ttl)) return e.v;
  c[key] = { v: e ? e.v : undefined, t: e ? e.t : 0, busy: true };
  Promise.resolve().then(fn).then((v) => { c[key] = { v, t: Date.now(), busy: false }; this.repaint(String(Date.now())); })
    .catch(() => { c[key] = { v: null, t: Date.now(), busy: false }; });
  return c[key].v;
};

/* ================= flynnos-power-flow ================= */
const FLOW_L = {
  vb: [960, 560],
  nodes: { pv1: [95, 90, 150, 96], eg1: [350, 90, 170, 100], pv2: [95, 470, 150, 96], eg2: [350, 470, 170, 100], bank: [350, 280, 250, 140], house: [640, 280, 230, 108], o0: [872, 160, 172, 230], o1: [872, 345, 172, 84], o2: [872, 470, 172, 84] },
  edges: { a: [[170, 90], [265, 90]], b: [[170, 470], [265, 470]], c: [[350, 140], [350, 210]], d: [[350, 420], [350, 350]], e: [[435, 90], [640, 90], [640, 226]], f: [[435, 470], [640, 470], [640, 334]] },
  labs: { a: [217, 74], b: [217, 454], c: [408, 176], d: [400, 386], e: [540, 74], f: [540, 454] },
  divider: [[780, 30], [780, 540]], other: [872, 32],
};
const FLOW_P = {
  vb: [400, 1035],
  nodes: { pv1: [100, 58, 170, 92], pv2: [300, 58, 170, 92], eg1: [100, 214, 170, 100], eg2: [300, 214, 170, 100], bank: [200, 404, 250, 140], house: [200, 592, 260, 108], o0: [200, 812, 250, 200], o1: [110, 986, 170, 76], o2: [290, 986, 170, 76] },
  edges: { a: [[100, 104], [100, 164]], b: [[300, 104], [300, 164]], c: [[140, 264], [140, 334]], d: [[260, 264], [260, 334]], e: [[40, 264], [40, 592], [110, 592]], f: [[360, 264], [360, 592], [290, 592]] },
  labs: { a: [100, 134], b: [300, 134], c: [140, 300], d: [260, 300], e: [40, 430], f: [360, 430] },
  divider: [[10, 688], [390, 688]], other: [200, 704], portrait: true,
};
function rpath(pts, r = 16) {
  let d = `M${pts[0][0]},${pts[0][1]}`;
  for (let i = 1; i < pts.length; i++) {
    const [x, y] = pts[i];
    if (i < pts.length - 1) {
      const [px, py] = pts[i - 1]; const [nx, ny] = pts[i + 1];
      const d1 = Math.hypot(x - px, y - py); const d2 = Math.hypot(nx - x, ny - y); const rr = Math.min(r, d1 / 2, d2 / 2);
      const ax = x - (x - px) / d1 * rr; const ay = y - (y - py) / d1 * rr; const bx = x + (nx - x) / d2 * rr; const by = y + (ny - y) / d2 * rr;
      d += ` L${ax},${ay} Q${x},${y} ${bx},${by}`;
    } else d += ` L${x},${y}`;
  }
  return d;
}
const chamfer = (w, h, c = 12) => `M${c},0 H${w} V${h - c} L${w - c},${h} H0 V${c} Z`;
const sicon = (name, x, y, s, col) => `<svg x="${x}" y="${y}" width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="${col}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${ICONS[name] || ''}</svg>`;
const flowSpeed = (P) => 14 + 40 * Math.sqrt(Math.max(0, P) / 1000);
const tv = (v, u, col, size = 30, glow = true) => `<text class="t-val" style="fill:${col};font-size:${size}px"${glow ? ' filter="url(#glowS)"' : ''}>${v}<tspan class="t-unit"> ${u}</tspan></text>`;

class FlowCard extends FO {
  static defaults = { code: 'PWR·01', title: 'Live power flow', load_name: 'Caravan', load_icon: 'caravan', pv1: 'Main array', pv2: 'Panels', others: [
    { title: 'EcoFlow', sub: 'Portable battery', icon: 'eco' }, { title: 'Pump house', sub: 'Victron · BLE', icon: 'pump' }, { title: 'Gate', sub: '100 W system', icon: 'gate' }] };
  ids(h, c) { const o = []; for (const n of [1, 2]) { const p = INV(n).pre; o.push(INV(n).up); for (const k of ['pv_power', 'pv_voltage', 'pv_current', 'output_power', 'output_voltage', 'battery_power', 'inverter_temperature', 'working_mode', 'warning']) o.push(p + k); }
    for (const p of packIds(h, c)) for (const k of ['soc', 'power', 'current', 'voltage', 'charge', 'capacity']) o.push(pkId(p, k));
    for (const x of c.others || []) { if (x.soc) o.push(x.soc); if (x.power) o.push(x.power); for (const r of x.rows || []) if (r.entity) o.push(r.entity); } return o; }
  static css = `
.flow{display:block;width:100%;height:auto}.flow.portrait{display:none}
@container (max-width:640px){.flow.land{display:none}.flow.portrait{display:block}.legend .r{margin-left:0!important}}
.flow text{font-family:var(--mono)}
.t-title{font:500 10.5px var(--mono);letter-spacing:.18em;fill:var(--dim)}.t-sub{font:500 9px var(--mono);letter-spacing:.14em;fill:var(--mute)}
.t-val{font:600 30px var(--display);letter-spacing:.01em}.t-unit{font:500 12px var(--mono);fill:var(--dim)}
.t-meta{font:500 9.5px var(--mono);letter-spacing:.08em;fill:var(--dim)}.t-lab{font:600 11px var(--mono);letter-spacing:.06em}
.track{fill:none;stroke-width:2;opacity:.22}.halo{fill:none;stroke-width:9;opacity:.06}
.dots{fill:none;stroke-width:4.5;stroke-linecap:round;stroke-dasharray:0 18;animation:flow var(--dur) linear infinite}.dots.rev{animation-direction:reverse}
@keyframes flow{to{stroke-dashoffset:-18}}
.node-bg{fill:rgba(10,15,20,.96)}.breath{opacity:.5}
@keyframes breath{0%,100%{opacity:.35}50%{opacity:.9}}
.legend{display:flex;flex-wrap:wrap;gap:8px 20px;margin-top:6px;padding-top:12px;border-top:1px solid var(--line-2);font:500 10px/1 var(--mono);letter-spacing:.16em;color:var(--mute);text-transform:uppercase}
.legend span{display:inline-flex;align-items:center;gap:8px}.legend i{width:18px;height:2px;display:inline-block;box-shadow:0 0 6px currentColor;background:currentColor}.legend .r{margin-left:auto}`;
  model(h, c) {
    const a = invModel(h, 1, c); const b = invModel(h, 2, c); const bk = bankModel(h, c);
    const ch = (w) => ({ P: w == null ? 0 : Math.abs(w), col: w != null && w < 0 ? COL.ember : COL.cyan, rev: w != null && w < 0, lab: w == null ? '—' : (w > 0 ? '+' : w < 0 ? '−' : '') + pw(Math.abs(w)).join(' ').replace(/^(\S+) /, '$1 '), has: w != null });
    const mk = (w, col) => ({ P: w == null ? 0 : w, col, rev: false, lab: w == null ? '—' : pw(w).join(' '), has: w != null });
    return { a, b, bk, edges: { a: mk(a.pv, COL.amber), b: mk(b.pv, COL.amber), c: ch(a.bat), d: ch(b.bat), e: mk(a.out, COL.bone), f: mk(b.out, COL.bone) },
      house: sum([a.out, b.out]), outV: avg([a.outV, b.outV]) };
  }
  node(k, [cx, cy, w, h], m, c, L) {
    const x = cx - w / 2; const y = cy - h / 2; const C = COL; let g = `<g transform="translate(${x},${y})">`;
    const body = (col) => `<path d="${chamfer(w, h)}" fill="${col}" opacity=".05" transform="translate(-3,-3) scale(${(w + 6) / w},${(h + 6) / h})" class="breath"/><path d="${chamfer(w, h)}" class="node-bg" stroke="${col}" stroke-opacity=".55"/>`;
    const head = (ic, t, s, col, ox = 40) => `${sicon(ic, 12, 11, 20, col)}<text x="${ox}" y="24" class="t-title" style="fill:${C.bone}">${esc(t)}</text><text x="${ox}" y="37" class="t-sub">${esc(s)}</text>`;
    if (k === 'pv1' || k === 'pv2') {
      const iv = k === 'pv1' ? m.a : m.b; const [v, u] = pw(iv.pv);
      g += body(C.amber) + head('panel', k === 'pv1' ? 'PV 1' : 'PV 2', (k === 'pv1' ? c.pv1 : c.pv2).toUpperCase(), C.amber)
        + `<g transform="translate(12,${h - 26})">${tv(v, u, C.amber, 30)}</g><text x="12" y="${h - 10}" class="t-meta">${iv.pvV == null ? '—' : f(iv.pvV) + ' V'} · ${iv.pvA == null ? '—' : f(iv.pvA, 1) + ' A'}</text>`;
    } else if (k === 'eg1' || k === 'eg2') {
      const iv = k === 'eg1' ? m.a : m.b; const mode = iv.mode && !gone({ state: iv.mode }) ? String(iv.mode).toUpperCase() : '—'; const col = iv.up === false ? C.ember : C.cyan;
      g += body(col) + head('inverter', `EG4 · ${iv.n}`, '3000EHV-48', col)
        + `<rect x="12" y="52" width="${Math.max(62, mode.length * 7.6 + 14)}" height="20" fill="rgba(57,230,240,.07)" stroke="${col}" stroke-opacity=".5"/><text x="${12 + Math.max(62, mode.length * 7.6 + 14) / 2}" y="66" text-anchor="middle" class="t-meta" style="fill:${col};letter-spacing:.14em">${esc(mode)}</text>`
        + `${sicon('thermo', w - 76, 52, 18, C.dim)}<text x="${w - 12}" y="70" text-anchor="end" class="t-val" style="fill:${C.bone};font-size:22px">${f(iv.temp.v)}<tspan class="t-unit">${esc(iv.temp.u)}</tspan></text>`
        + `<text x="12" y="${h - 10}" class="t-meta" style="fill:${C.mute};font-size:8.5px">${quiet(iv.warn) ? (iv.up === false ? 'NOT REPORTING' : '') : 'ⓘ ' + esc(String(iv.warn).toUpperCase().slice(0, 26))}</text>`;
    } else if (k === 'bank') {
      const bk = m.bk; const [v, u] = pw(bk.w, true); const col = bk.w != null && bk.w < 0 ? C.ember : C.cyan;
      g += body(C.cyan) + ring(56, h / 2, 38, bk.soc, C.cyan, 6) + `<text x="56" y="${h / 2 + 8}" text-anchor="middle" class="t-val" style="fill:${C.cyan};font-size:28px">${f(bk.soc)}<tspan class="t-unit" style="font-size:11px">%</tspan></text>`
        + `${sicon('battery', 112, 14, 16, C.cyan)}<text x="133" y="26" class="t-title" style="fill:${C.bone}">BATTERY BANK</text><text x="112" y="44" class="t-sub">${bk.nok} OF ${bk.n} PACKS · LFP</text>`
        + `<g transform="translate(112,80)">${tv(v, u, col, 26)}</g><text x="112" y="100" class="t-meta">${f(bk.v, 1)} V · ${sgn(bk.a, 1)} A</text><text x="112" y="118" class="t-meta" style="fill:${C.mute}">${f(bk.ah)} / ${f(bk.cap)} Ah</text>`;
    } else if (k === 'house') {
      const [v, u] = pw(m.house);
      g += body(C.bone) + head(c.load_icon || 'house', String(c.load_name || 'House').toUpperCase() + ' LOAD', `AC · ${f(m.outV, 1)} V`, C.bone)
        + `<g transform="translate(12,${h - 26})">${tv(v, u, C.bone, 30)}</g><text x="12" y="${h - 10}" class="t-meta">EG4 1 · ${pw(m.a.out).join(' ')}  EG4 2 · ${pw(m.b.out).join(' ')}</text>`;
    } else {
      const hs = this._hass; const o = (c.others || [])[Number(k[1])] || {}; const live = (o.soc && !gone(S(hs, o.soc))) || (o.power && !gone(S(hs, o.power)));
      if (!live) {
        g += `<path d="${chamfer(w, h)}" fill="rgba(10,15,20,.6)" stroke="${C.mute}" stroke-dasharray="4 4" opacity=".7"/>${sicon(o.icon || 'chip', 12, 11, 18, C.mute)}<text x="38" y="24" class="t-title" style="fill:${C.mute}">${esc((o.title || '').toUpperCase())}</text><text x="38" y="37" class="t-sub" style="fill:#45555f">${esc((o.sub || '').toUpperCase())}</text><text x="12" y="${h - 16}" class="t-meta" style="fill:${C.amber};opacity:.55;letter-spacing:.16em">+ NOT LINKED YET</text>`;
      } else {
        const soc = o.soc ? N(hs, o.soc) : null; const p = o.power ? N(hs, o.power) : null; const rows = o.rows || [];
        const ry = rows.length ? 76 : h - 38;
        g += body(C.eco) + head(o.icon || 'chip', o.title.toUpperCase(), (o.sub || '').toUpperCase(), C.eco, 38)
          + (soc != null ? ring(36, ry, 22, soc, C.eco, 4) + `<text x="36" y="${ry + 5}" text-anchor="middle" class="t-val" style="fill:${C.eco};font-size:16px">${f(soc)}<tspan class="t-unit" style="font-size:9px">%</tspan></text>` : '')
          + `<text x="${soc != null ? 70 : 12}" y="${ry + 4}" class="t-meta" style="fill:${C.bone}">${p == null ? '' : esc((o.power_label ? o.power_label + ' ' : '') + pw(p).join(' '))}</text>`;
        rows.forEach((r, i) => {
          const y = 124 + i * 24; const v = r.entity ? N(hs, r.entity) : null;
          g += `<line x1="12" y1="${y - 15}" x2="${w - 12}" y2="${y - 15}" stroke="${C.mute}" stroke-opacity=".25"/>`
            + `<text x="12" y="${y}" class="t-sub">${esc(String(r.label || '').toUpperCase())}</text>`
            + `<text x="${w - 12}" y="${y}" text-anchor="end" class="t-meta" style="fill:${v ? C.bone : C.dim}">${v == null ? '—' : esc(pw(v).join(' '))}</text>`;
        });
      }
    }
    return g + '</g>';
  }
  svg(L, m, c, sfx) {
    const [vw, vh] = L.vb; const C = COL;
    let s = `<svg class="flow ${L.portrait ? 'portrait' : 'land'}" viewBox="0 0 ${vw} ${vh}" role="img" aria-label="Live power flow"><defs>${GLOW}<pattern id="mg" width="20" height="20" patternUnits="userSpaceOnUse"><path d="M20 0H0V20" fill="none" stroke="#1e2c36" stroke-opacity=".5"/></pattern></defs>
<rect width="${vw}" height="${vh}" fill="url(#mg)" opacity=".5"/>`;
    const [[x1, y1], [x2, y2]] = L.divider;
    s += `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="${C.mute}" stroke-dasharray="2 6" opacity=".6"/><text x="${L.other[0]}" y="${L.other[1]}" text-anchor="middle" class="t-sub" style="letter-spacing:.24em">OTHER SYSTEMS</text>`;
    for (const id of Object.keys(L.edges)) {
      const e = m.edges[id]; const d = rpath(L.edges[id]); const on = e.P >= 1;
      s += `<path d="${d}" class="halo" stroke="${e.col}"/><path d="${d}" class="track" stroke="${e.col}" ${on ? '' : 'stroke-dasharray="3 5"'}/>`;
      if (on) s += `<path d="${d}" class="dots ${e.rev ? 'rev' : ''}" stroke="${e.col}" style="--dur:${(18 / flowSpeed(e.P)).toFixed(3)}s" filter="url(#glow)"/>`;
    }
    for (const [k, v] of Object.entries(L.nodes)) s += this.node(k, v, m, c, L);
    for (const id of Object.keys(L.edges)) {
      const e = m.edges[id]; const [lx, ly] = L.labs[id]; const w = e.lab.length * 7 + 14; const on = e.P >= 1;
      s += `<g transform="translate(${lx - w / 2},${ly - 10})"><rect width="${w}" height="20" fill="#07090c" stroke="${on ? e.col : C.mute}" stroke-opacity="${on ? 0.45 : 0.4}"/><text x="${w / 2}" y="14" text-anchor="middle" class="t-lab" style="fill:${on ? e.col : C.mute}">${esc(e.lab)}</text></g>`;
    }
    s += '</svg>';
    return s.replace(/id="(glow|glowS|mg)"/g, `id="$1${sfx}"`).replace(/url\(#(glow|glowS|mg)\)/g, `url(#$1${sfx})`);
  }
  render(h, c) {
    const m = this.model(h, c);
    const mode = [m.a.mode, m.b.mode].find((x) => x && !gone({ state: x }));
    const chips = `${mode ? `<span class="chip">${esc(String(mode).toUpperCase())}</span>` : ''}<span class="chip mute"><span class="dot sm"></span>LIVE</span>`;
    return this.frame(`${this.svg(FLOW_L, m, c, 'L')}${this.svg(FLOW_P, m, c, 'P')}
<div class="legend"><span style="color:var(--amber)"><i></i>Solar</span><span style="color:var(--cyan)"><i></i>Charge</span><span style="color:var(--ember)"><i></i>Discharge</span><span style="color:var(--bone)"><i></i>Load</span><span style="color:var(--mute)"><i style="background:none;border-top:1px dashed currentColor;box-shadow:none"></i>Not linked</span><span class="r">Dot speed ∝ √ power</span></div>`, { chips });
  }
}
reg('flynnos-power-flow', FlowCard, 'Live power flow: PV, EG4 inverters, battery bank, house load, other systems');

/* ================= flynnos-bank ================= */
const bankIds = (h, c) => { const o = []; for (const p of packIds(h, c)) for (const k of ['soc', 'power', 'current', 'voltage', 'charge', 'capacity', 'num_cycles', 'cell_volt_delta', 'temperatures_1', 'temperatures_2', 'temperatures_3', 'temperatures_4', 'temperatures_5', 'temperatures_6']) o.push(pkId(p, k)); for (const n of [1, 2]) o.push(INV(n).pre + 'battery_power'); return o; };
function packTemps(h, p) {
  const t = []; for (let i = 1; i <= 8; i++) { const r = temp(h, pkId(p, 'temperatures_' + i)); if (r.v != null) t.push(r); }
  return t;
}
class BankCard extends FO {
  static defaults = { variant: 'full', floor_pct: 20, nominal_v: 51.2 };
  ids(h, c) { return bankIds(h, c); }
  static css = `
.hdr{display:grid;grid-template-columns:240px minmax(0,1fr) 400px;gap:28px;align-items:center}
.bigring{position:relative;width:200px;height:200px;margin:0 auto}.bigring svg{width:100%;height:100%}
.bigring .c{position:absolute;inset:0;display:grid;place-content:center;text-align:center}
.bigring .num{font-size:58px}.bigring sup{font:600 18px var(--display);vertical-align:top;position:relative;top:8px}
.bigcap{text-align:center;margin-top:10px}
.kvgrid .kv:nth-child(3n){border-right:0}.kvgrid .kv:nth-child(n+4){border-bottom:0}
.spread .track{position:relative;height:66px;margin-top:10px}
.spread .axis{position:absolute;left:0;right:0;top:26px;height:2px;background:var(--graphite)}
.spread .band{position:absolute;top:18px;height:18px;background:rgba(255,194,71,.12);border:1px solid rgba(255,194,71,.5);border-width:0 1px}
.spread .mk{position:absolute;top:14px;width:2px;height:26px;background:var(--cyan);box-shadow:0 0 6px var(--cyan);transform:translateX(-1px)}
.spread .mk.lo{background:var(--ember);box-shadow:0 0 8px var(--ember)}
.spread .mk span{position:absolute;top:-14px;left:50%;transform:translateX(-50%);font:500 9px var(--mono);color:var(--dim)}
.spread .sc{display:flex;justify-content:space-between;font:500 9px var(--mono);color:var(--mute);letter-spacing:.1em}
.spread p{margin-top:14px;font:13px/1.45 var(--sans);color:var(--soft)}
.soc-row{display:flex;align-items:flex-end;gap:18px;flex-wrap:wrap}.soc-big{font-size:76px}
.soc-big sup{font:600 22px var(--display);vertical-align:top;margin-left:2px;position:relative;top:10px}
.soc-side{display:grid;gap:6px;padding-bottom:6px;justify-items:start}.soc-side .num{font-size:24px}
.socbar{position:relative;height:14px;margin:16px 0 6px;background:rgba(30,44,54,.6)}
.socbar>i{position:absolute;left:0;top:0;bottom:0;background:linear-gradient(90deg,rgba(57,230,240,.35),var(--cyan));box-shadow:0 0 14px rgba(57,230,240,.5)}
.socbar::after{content:"";position:absolute;inset:0;background:repeating-linear-gradient(90deg,transparent 0 calc(5% - 2px),var(--panel) calc(5% - 2px) 5%)}
.socbar .floor{position:absolute;top:-5px;bottom:-5px;width:1px;background:var(--ember);z-index:2;box-shadow:0 0 6px var(--ember)}
.socscale{display:flex;justify-content:space-between;gap:6px;font:500 9px var(--mono);letter-spacing:.1em;color:var(--mute)}
.eta{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-top:16px}
.eta>div{border:1px solid var(--line);padding:10px 12px;background:rgba(57,230,240,.04)}
.eta .num{font-size:30px;margin:6px 0 4px}
.eta .ghost{border-style:dashed;border-color:var(--faint);background:transparent;opacity:.6}.eta .ghost .num{color:var(--soft)}
.eta small{font:500 9.5px/1.35 var(--mono);color:var(--mute);letter-spacing:.06em;display:block}
@container (max-width:1000px){.hdr{grid-template-columns:200px 1fr}.hdr .spread{grid-column:1/-1}}
@container (max-width:700px){.hdr{grid-template-columns:1fr;gap:18px}.bigring{width:170px;height:170px}
 .kvgrid{grid-template-columns:1fr 1fr}.kvgrid .kv{border-right:1px solid var(--line-2)!important;border-bottom:1px solid var(--line-2)!important}.kvgrid .kv:nth-child(2n){border-right:0!important}.kvgrid .kv:nth-child(n+5){border-bottom:0!important}.soc-big{font-size:64px}}`;
  render(h, c) {
    const b = bankModel(h, c); const chg = b.w != null && b.w > 20; const dis = b.w != null && b.w < -20;
    const [pv, pu] = pw(b.w, true); const col = dis ? 'glow-e' : 'glow-c';
    const stateChip = b.w == null ? `<span class="chip mute">NO DATA</span>` : chg ? `<span class="chip">${ico('bolt')}Charging</span>` : dis ? `<span class="chip ember">${ico('bolt')}Discharging</span>` : `<span class="chip info">Idle</span>`;
    const reporting = `<span class="chip ${b.nok === b.n && b.n ? '' : 'warn'}"><span class="dot sm ${b.nok === b.n && b.n ? '' : 'warn'}"></span>${b.nok} / ${b.n} reporting</span>`;
    const probs = b.rows.some((r) => (S(h, `binary_sensor.pack_${r.p}_pack_${r.p}_problem`) || {}).state === 'on');
    if (c.variant === 'compact') {
      const floor = b.floor;
      const full = b.full ? `<div><div class="lbl sm" style="color:var(--cyan)">▲ Full at</div><div class="num glow-c">${whenHtml(b.full.at, b.full.hrs)}</div><small>${inDur(b.full.hrs) || 'at this rate'} · ${f(b.full.ah)} Ah to go at ${f(b.full.a)} A</small></div>`
        : `<div class="ghost"><div class="lbl sm">▲ Full at</div><div class="num">—</div><small>${chg ? 'already full' : 'shown while charging'}</small></div>`;
      const lasts = b.lasts ? `<div><div class="lbl sm" style="color:var(--ember)">▼ Lasts until</div><div class="num glow-e">${whenHtml(b.lasts.at, b.lasts.hrs)}</div><small>${inDur(b.lasts.hrs) || 'at this draw'} · down to ${b.lasts.floor}% floor</small></div>`
        : `<div class="ghost"><div class="lbl sm">▼ Lasts until</div><div class="num">—</div><small>shown while discharging</small></div>`;
      return this.frame(`<div class="soc-row"><div class="num soc-big ${b.soc == null ? 'na' : 'glow-c'}">${f(b.soc)}<sup>%</sup></div><div class="soc-side">${stateChip}<div><span class="num ${col}">${pv}</span><span class="unit">${pu}</span></div><div class="lbl sm" style="color:var(--dim)">${sgn(b.I, 1)} A · ${f(b.v, 1)} V${b.rate != null ? ' · ' + sgn(b.rate, 1) + ' %/h' : ''}</div></div></div>
<div class="socbar"><i style="width:${clamp(b.soc || 0, 0, 100)}%"></i><span class="floor" style="left:${floor}%" title="${floor}% floor"></span></div>
<div class="socscale"><span>0</span><span style="color:var(--ember)">▲ ${floor}% FLOOR</span><span>${f(b.ah)} / ${f(b.cap)} Ah</span><span>100</span></div>
<div class="eta">${full}${lasts}</div>`, { code: c.code || 'BAT·02', title: c.title || 'Bank state', chips: reporting });
    }
    /* full variant */
    const temps = b.rows.flatMap((r) => packTemps(h, r.p)); const tu = tunit(h);
    const tmin = temps.length ? Math.min(...temps.map((t) => t.v)) : null; const tmax = temps.length ? Math.max(...temps.map((t) => t.v)) : null;
    const cyc = b.rows.map((r) => r.cyc).filter((x) => x != null);
    const worst = b.rows.filter((r) => r.delta != null).sort((x, y) => y.delta - x.delta)[0];
    const sp = b.lo != null ? b.hi - b.lo : null;
    const marks = b.ok.slice().sort((x, y) => x.soc - y.soc).map((r, k) => `<div class="mk ${r.soc === b.lo ? 'lo' : ''}" style="left:${clamp(r.soc, 0, 100)}%"><span style="${k % 2 ? 'top:28px' : ''}">P${b.rows.indexOf(r) + 1}</span></div>`).join('');
    const body = `<div class="hdr"><div><div class="bigring"><svg viewBox="0 0 200 200"><defs>${GLOW}</defs>${ring(100, 100, 74, b.soc, dis ? COL.ember : COL.cyan, 10, 60)}</svg><div class="c"><span class="num ${b.soc == null ? 'na' : dis ? 'glow-e' : 'glow-c'}" style="font-size:58px">${f(b.soc)}<sup>%</sup></span><span class="lbl sm" style="margin-top:6px">SOC</span></div></div><div class="lbl sm bigcap">CAPACITY-WEIGHTED · BMS</div></div>
<div class="kvgrid">
 <div class="kv"><span class="lbl sm">Stored</span><span class="num">${f(b.kwh, 1)}<span class="unit">/ ${f(b.kwhCap, 1)} kWh</span></span><small>${f(b.ah)} / ${f(b.cap)} Ah</small></div>
 <div class="kv"><span class="lbl sm">Bank power</span><span class="num ${dis ? 'c-ember' : 'c-cyan'}">${pv}<span class="unit">${pu}</span></span><small>${sgn(b.I, 1)} A · ${chg ? 'charging' : dis ? 'discharging' : 'idle'}</small></div>
 <div class="kv"><span class="lbl sm">Voltage</span><span class="num">${f(b.v, 2)}<span class="unit">V</span></span><small>packs ${b.ok.length ? f(Math.min(...b.ok.map((r) => r.v)), 2) + ' – ' + f(Math.max(...b.ok.map((r) => r.v)), 2) + ' V' : '—'}</small></div>
 <div class="kv"><span class="lbl sm">Worst cell Δ</span><span class="num">${worst ? f(worst.delta * 1000) : '—'}<span class="unit">mV</span></span><small>${worst ? 'pack ' + short(worst.p) : 'no data'}</small></div>
 <div class="kv"><span class="lbl sm">Temps</span><span class="num">${f(tmin)} – ${f(tmax)}<span class="unit">${esc(tu)}</span></span><small>${temps.length} sensors</small></div>
 <div class="kv"><span class="lbl sm">Cycles</span><span class="num">${cyc.length ? Math.min(...cyc) + ' – ' + Math.max(...cyc) : '—'}</span><small>${cyc.length ? 'spread ' + (Math.max(...cyc) - Math.min(...cyc)) + ' cycles' : ''}</small></div></div>
<div class="spread"><div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap"><span class="lbl sm">Pack SOC spread</span>${sp != null ? `<span class="chip ${sp >= 30 ? 'warn' : 'info'}">${sp >= 15 ? ico('alert') : ''}${f(b.lo)} – ${f(b.hi)}% · ${f(sp)} pts</span>` : ''}</div>
<div class="track"><div class="axis"></div>${sp != null ? `<div class="band" style="left:${b.lo}%;width:${sp}%"></div>` : ''}${marks}</div>
<div class="sc"><span>0%</span><span>25</span><span>50</span><span>75</span><span>100%</span></div>
<p>Packs drift apart in SOC while the cells inside each pack stay tight. A full absorb charge usually re-syncs the counters.</p></div></div>`;
    return this.frame(body, { code: c.code || 'BAT·01', title: c.title || `Battery bank · ${b.n} packs · JBD BMS over BLE`, chips: reporting + `<span class="chip ${probs ? 'bad' : ''}">${ico('shield')}${probs ? 'Protection active' : 'Protection clear'}</span>` });
  }
}
reg('flynnos-bank', BankCard, 'Battery bank: SOC ring, stored energy, full-at / lasts-until, pack spread');

/* ================= flynnos-pack / pack-grid ================= */
function cellSVG(cells) {
  const W = 380; const H = 86; const pl = 34; const pb = 14; const n = cells.length || 16; const gap = 4;
  const vals = cells.filter((x) => x != null);
  if (vals.length < 2) return `<div class="empty">no cell data</div>`;
  const mn = Math.min(...vals); const mx = Math.max(...vals); const span = Math.max(mx - mn, 3);
  const lo = mn - 0.15 * span - 1; const hi = mx + 0.15 * span + 1; const bw = (W - pl - gap * (n - 1)) / n;
  let s = `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Cell voltages"><text x="${pl - 6}" y="${H - pb}" text-anchor="end" style="font-size:8.5px;fill:#5f727d">${(lo / 1000).toFixed(3)}</text><text x="${pl - 6}" y="8" text-anchor="end" style="font-size:8.5px;fill:#5f727d">${(hi / 1000).toFixed(3)}</text><line x1="${pl}" x2="${W}" y1="${H - pb}" y2="${H - pb}" stroke="#1e2c36"/>`;
  cells.forEach((v, i) => {
    const x = pl + i * (bw + gap);
    if (v == null) { s += `<rect x="${x}" y="${H - pb - 2}" width="${bw}" height="2" fill="#33444f"/><text x="${x + bw / 2}" y="${H - 2}" text-anchor="middle" style="font-size:8.5px;fill:#5f727d">${i + 1}</text>`; return; }
    const isMin = v === mn && mx !== mn; const isMax = v === mx && mx !== mn; const col = isMin ? COL.ember : isMax ? COL.cyan : '#3f7f88'; const hh = (v - lo) / (hi - lo) * (H - pb - 2);
    s += `<rect x="${x}" y="${H - pb - hh}" width="${bw}" height="${hh}" fill="${col}" fill-opacity="${isMin || isMax ? 0.9 : 0.45}"${isMin || isMax ? ` style="filter:drop-shadow(0 0 4px ${col})"` : ''}/><rect x="${x}" y="${H - pb - hh}" width="${bw}" height="1.5" fill="${col}"/>
<text x="${x + bw / 2}" y="${H - 2}" text-anchor="middle" style="font-size:8.5px;fill:${isMin ? '#ff7a1a' : isMax ? '#39e6f0' : '#5f727d'}">${i + 1}</text>`;
  });
  return s + '</svg>';
}
const PACK_CSS = `
.pack{position:relative}.pack .top2{display:flex;justify-content:space-between;align-items:flex-start;gap:8px;flex-wrap:wrap}
.pack h3{font:600 18px var(--display);letter-spacing:.14em}.pack h3 small{font:500 10px var(--mono);letter-spacing:.12em;color:var(--mute);margin-left:8px}
.pack .body{display:grid;grid-template-columns:118px 1fr;gap:16px;align-items:center;margin:14px 0 12px}
.ringbox{position:relative;width:118px;height:118px}.ringbox svg{width:100%;height:100%}
.ringbox .c{position:absolute;inset:0;display:grid;place-content:center;text-align:center}
.ringbox .num{font-size:34px}.ringbox sup{font:600 12px var(--display);vertical-align:top;position:relative;top:4px}
.ringbox small{font:500 9px var(--mono);color:var(--mute);letter-spacing:.08em;margin-top:4px}
.kv4{display:grid;grid-template-columns:1fr 1fr;gap:12px 10px}.kv4 .num{font-size:21px;display:block;margin-top:4px}
.trange{position:relative;height:4px;background:rgba(30,44,54,.8);margin-top:6px}.trange i{position:absolute;top:0;bottom:0;background:linear-gradient(90deg,var(--cyan),#9be9a8)}
.cells{border-top:1px solid var(--line-2);padding-top:12px}.cells .row{display:flex;justify-content:space-between;align-items:center;margin-bottom:8px;gap:6px;flex-wrap:wrap}
.cells svg{width:100%;height:auto;display:block}
.fets{display:flex;gap:6px;align-items:center;flex-wrap:wrap;justify-content:flex-end}
.tag{position:absolute;top:-1px;right:18px;transform:translateY(-50%);font:600 9px var(--mono);letter-spacing:.18em;padding:3px 7px;background:var(--void)}
.tag.lo{color:var(--ember);border:1px solid rgba(255,122,26,.5)}.tag.hi{color:var(--cyan);border:1px solid var(--line)}
.packs{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:16px}
@container (max-width:1000px){.packs{grid-template-columns:repeat(2,minmax(0,1fr))}}
@container (max-width:640px){.packs{grid-template-columns:1fr}}`;
function packTile(h, p, idx, tag) {
  const soc = pk(h, p, 'soc'); const lowC = tag === 'lo'; const col = lowC ? COL.ember : COL.cyan;
  const v = pk(h, p, 'voltage'); const a = pk(h, p, 'current'); const cyc = pk(h, p, 'num_cycles'); const ah = pk(h, p, 'charge');
  const cells = []; for (let i = 1; i <= 16; i++) { const x = pk(h, p, 'cell_volt_' + String(i).padStart(2, '0')); cells.push(x == null ? null : Math.round(x * 1000)); }
  const cv = cells.filter((x) => x != null); const dmv = cv.length ? Math.max(...cv) - Math.min(...cv) : null;
  const t = packTemps(h, p); const tmin = t.length ? Math.min(...t.map((x) => x.v)) : null; const tmax = t.length ? Math.max(...t.map((x) => x.v)) : null;
  const tc = t.map((x) => convT(x.v, x.u, '°C').v); const cmin = tc.length ? Math.min(...tc) : 0; const cmax = tc.length ? Math.max(...tc) : 0;
  const prob = (S(h, `binary_sensor.pack_${p}_pack_${p}_problem`) || {}).state;
  const sw = (k) => { const e = S(h, `switch.pack_${p}_pack_${p}_${k}`) || S(h, `binary_sensor.pack_${p}_pack_${p}_${k}_switch`); return !e || gone(e) ? null : e.state === 'on'; };
  const dotc = (v2) => `<span class="${v2 === null ? 'c-mute' : v2 ? 'c-cyan' : 'c-ember'}">●</span>`;
  const gone_ = soc == null;
  return `<section class="panel pack ${lowC ? 'ember' : ''} ${gone_ ? 'ghost' : ''}">${tag === 'lo' ? '<span class="tag lo">LOWEST</span>' : tag === 'hi' ? '<span class="tag hi">HIGHEST</span>' : ''}
<div class="top2"><h3>PACK ${idx}<small>BMS ··${short(p)}</small></h3><div class="fets"><span class="chip ${prob === 'on' ? 'bad' : 'mute'}"><span class="dot sm ${prob === 'on' ? 'bad' : gone_ ? 'off' : ''}"></span>PROT</span><span class="chip mute">CHG ${dotc(sw('charge'))} DSG ${dotc(sw('discharge'))}</span></div></div>
<div class="body"><div class="ringbox"><svg viewBox="0 0 118 118"><defs>${GLOW}</defs>${ring(59, 59, 44, soc, col, 7, 40)}</svg><div class="c"><span class="num ${gone_ ? 'na' : ''}" style="color:${gone_ ? '' : lowC ? 'var(--ember)' : 'var(--cyan)'}">${f(soc)}<sup>%</sup></span><small>${ah == null ? '—' : f(ah, 1)} Ah</small></div></div>
<div class="kv4"><div><span class="lbl sm">Voltage</span><span class="num">${f(v, 2)}<span class="unit">V</span></span></div>
<div><span class="lbl sm">Current</span><span class="num ${a == null ? 'na' : a > 0.05 ? 'c-cyan' : a < -0.05 ? 'c-ember' : ''}">${sgn(a, 1)}<span class="unit">A ${a > 0.05 ? '▲' : a < -0.05 ? '▼' : ''}</span></span></div>
<div><span class="lbl sm">Cycles</span><span class="num">${cyc == null ? '—' : Math.round(cyc)}</span></div>
<div><span class="lbl sm">Temp min / max</span><span class="num">${f(tmin)} / ${f(tmax)}<span class="unit">${t.length ? esc(t[0].u) : ''}</span></span><div class="trange"><i style="left:${clamp(cmin / 45 * 100, 0, 100)}%;width:${clamp((cmax - cmin) / 45 * 100, 1, 100)}%"></i></div></div></div></div>
<div class="cells"><div class="row"><span class="lbl sm">Cells · 16S · zoomed</span><span class="lbl sm">${cv.length ? `<span class="c-ember">▼ ${(Math.min(...cv) / 1000).toFixed(3)}</span> · <span class="c-cyan">▲ ${(Math.max(...cv) / 1000).toFixed(3)}</span> · Δ <b style="color:var(--bone)">${dmv} mV</b>` : 'no data'}</span></div>${cellSVG(cells)}</div></section>`;
}
class PackCard extends FO {
  ids(h, c) { const o = []; for (const k of ['soc', 'power', 'current', 'voltage', 'charge', 'num_cycles', 'temperatures_1', 'temperatures_2', 'temperatures_3', 'temperatures_4', 'temperatures_5', 'temperatures_6']) o.push(pkId(c.pack, k)); for (let i = 1; i <= 16; i++) o.push(pkId(c.pack, 'cell_volt_' + String(i).padStart(2, '0'))); return o; }
  static css = PACK_CSS;
  render(h, c) { if (!c.pack) throw new Error('set `pack:` to the 4-character pack id (e.g. the part between pack_ and _pack_)'); return packTile(h, c.pack, c.index || 1, c.tag); }
}
reg('flynnos-pack', PackCard, 'One battery pack tile: SOC ring, V, A, cycles, temps, 16-cell strip');
class PackGrid extends FO {
  ids(h, c) { return packIds(h, c).flatMap((p) => this.constructor.pids(p)); }
  static pids(p) { const o = []; for (const k of ['soc', 'power', 'current', 'voltage', 'charge', 'num_cycles', 'temperatures_1', 'temperatures_2', 'temperatures_3', 'temperatures_4', 'temperatures_5', 'temperatures_6']) o.push(pkId(p, k)); for (let i = 1; i <= 16; i++) o.push(pkId(p, 'cell_volt_' + String(i).padStart(2, '0'))); return o; }
  static css = PACK_CSS;
  render(h, c) {
    const ps = packIds(h, c); if (!ps.length) return this.frame(`<div class="empty">no battery packs found<br>(batmon publishes sensor.pack_*)</div>`, { code: 'BAT·03', title: 'Packs' });
    const socs = ps.map((p) => pk(h, p, 'soc')); const ok = socs.filter((x) => x != null); const lo = Math.min(...ok); const hi = Math.max(...ok);
    return `<div class="packs">${ps.map((p, i) => packTile(h, p, i + 1, ok.length > 1 && hi - lo >= 1 ? (socs[i] === lo ? 'lo' : socs[i] === hi ? 'hi' : '') : '')).join('')}</div>`;
  }
}
reg('flynnos-pack-grid', PackGrid, 'All discovered battery packs as tiles');

/* ================= flynnos-cell-map ================= */
class CellMap extends FO {
  static defaults = { scale_mv: 3 };
  ids(h, c) { return packIds(h, c).flatMap((p) => { const o = []; for (let i = 1; i <= 16; i++) o.push(pkId(p, 'cell_volt_' + String(i).padStart(2, '0'))); return o; }); }
  static css = `.heat svg{width:100%;height:auto;display:block}.heat text{font:500 9px var(--mono);fill:var(--mute)}`;
  render(h, c) {
    const ps = packIds(h, c); const W = 860; const pl = 74; const pt = 18; const cw = (W - pl - 60) / 16; const ch = 28; const H = pt + ps.length * ch + 34; const sc = c.scale_mv;
    const col = (d) => { const t = clamp(d / sc, -1, 1); if (Math.abs(t) < 0.25) return 'rgba(30,44,54,.75)'; return t < 0 ? `rgba(255,122,26,${(0.12 + 0.8 * -t).toFixed(2)})` : `rgba(57,230,240,${(0.12 + 0.8 * t).toFixed(2)})`; };
    let s = '';
    for (let i = 0; i < 16; i++) s += `<text x="${pl + i * cw + cw / 2}" y="${pt - 6}" text-anchor="middle">${i + 1}</text>`;
    ps.forEach((p, r) => {
      const cells = []; for (let i = 1; i <= 16; i++) { const x = pk(h, p, 'cell_volt_' + String(i).padStart(2, '0')); cells.push(x == null ? null : x * 1000); }
      const cv = cells.filter((x) => x != null); const pm = cv.length ? cv.reduce((a, b) => a + b, 0) / cv.length : 0;
      s += `<text x="${pl - 10}" y="${pt + r * ch + ch / 2 + 3}" text-anchor="end">P${r + 1} ··${short(p)}</text>`;
      cells.forEach((v, i) => {
        if (v == null) { s += `<rect x="${pl + i * cw + 1}" y="${pt + r * ch + 1}" width="${cw - 2}" height="${ch - 2}" fill="none" stroke="#33444f" stroke-dasharray="2 3"/>`; return; }
        const d = v - pm; s += `<rect x="${pl + i * cw + 1}" y="${pt + r * ch + 1}" width="${cw - 2}" height="${ch - 2}" fill="${col(d)}"/>`;
        if (Math.abs(d) >= sc * 0.5) s += `<text x="${pl + i * cw + cw / 2}" y="${pt + r * ch + ch / 2 + 3}" text-anchor="middle" style="fill:#07090c;font-weight:600">${d > 0 ? '+' : ''}${Math.round(d)}</text>`;
      });
      s += `<text x="${W - 50}" y="${pt + r * ch + ch / 2 + 3}" style="fill:#a3b5bf">Δ${cv.length ? Math.round(Math.max(...cv) - Math.min(...cv)) : '—'}</text>`;
    });
    const ly = pt + ps.length * ch + 14; s += `<text x="${pl}" y="${ly + 8}">−${sc} mV</text>`;
    for (let i = 0; i < 20; i++) s += `<rect x="${pl + 44 + i * 10}" y="${ly}" width="10" height="9" fill="${col(-sc + i * 2 * sc / 19)}"/>`;
    s += `<text x="${pl + 252}" y="${ly + 8}">+${sc} mV</text>`;
    return this.frame(ps.length ? `<div class="heat"><svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Cell map">${s}</svg></div>` : `<div class="empty">no battery packs found</div>`,
      { code: c.code || 'BAT·08', title: c.title || 'Cell map · each cell vs its pack mean (mV)', chips: `<span class="chip info">${ps.length * 16} cells · scale ±${sc} mV</span>` });
  }
}
reg('flynnos-cell-map', CellMap, 'Heat map of every cell against its pack mean');

/* ================= flynnos-inverter ================= */
class InverterCard extends FO {
  static defaults = { code: 'INV·04', title: 'Inverters', inverters: [1, 2] };
  ids(h, c) { return c.inverters.flatMap((n) => [INV(n).up].concat(['pv_power', 'output_power', 'output_voltage', 'inverter_temperature', 'working_mode', 'warning'].map((k) => INV(n).pre + k))); }
  static css = `.inv{display:grid;grid-template-columns:auto 1fr auto;gap:4px 14px;align-items:center;padding:12px 0;border-top:1px solid var(--line-2)}
.inv:first-of-type{border-top:0;padding-top:2px}
.inv .ic{width:38px;height:38px;border:1px solid var(--line);display:grid;place-items:center;color:var(--cyan);grid-row:span 2;background:rgba(57,230,240,.04)}.inv .ic .ico{width:22px;height:22px}
.inv h4{font:600 16px var(--display);letter-spacing:.12em}.inv .kv2{display:flex;gap:14px;font:500 10px var(--mono);letter-spacing:.1em;color:var(--mute);flex-wrap:wrap}.inv .kv2 b{color:var(--bone);font-weight:500;margin-left:4px}
.inv .tmp{text-align:right;grid-row:span 2}.inv .tmp .num{font-size:26px}
.tbar{width:84px;height:4px;background:rgba(30,44,54,.8);margin-top:6px;position:relative;margin-left:auto}.tbar i{position:absolute;left:0;top:0;bottom:0;background:linear-gradient(90deg,var(--cyan),var(--amber))}
.inv .chips2{grid-column:2/4;display:flex;gap:6px;flex-wrap:wrap;margin-top:6px}`;
  render(h, c) {
    const ms = c.inverters.map((n) => invModel(h, n, c)); const up = ms.filter((m) => m.up === true).length;
    return this.frame(ms.map((m) => {
      const [pv, pu] = pw(m.pv); const [ac, au] = pw(m.out); const tc = m.temp.v == null ? 0 : convT(m.temp.v, m.temp.u, '°C').v;
      const mode = m.mode && !gone({ state: m.mode }) ? String(m.mode).toUpperCase() : null;
      return `<div class="inv"><div class="ic">${ico('inverter')}</div><h4>EG4 · ${m.n}</h4>
<div class="tmp"><span class="num ${m.temp.v == null ? 'na' : ''}">${f(m.temp.v)}</span><span class="unit">${esc(m.temp.u)}</span><div class="tbar"><i style="width:${clamp(tc / 80 * 100, 0, 100)}%"></i></div></div>
<div class="kv2"><span>PV<b>${pv} ${pu}</b></span><span>AC<b>${ac} ${au}</b></span><span>OUT<b>${f(m.outV, 1)} V</b></span></div>
<div class="chips2">${mode ? `<span class="chip">${esc(mode)}</span>` : ''}${m.up === false || (!m.present && m.up == null) ? '<span class="chip bad">not reporting</span>' : ''}${!quiet(m.warn) ? `<span class="chip info">${ico('info')}${esc(m.warn)}</span>` : ''}${m.faultOn ? `<span class="chip bad">${esc(m.fault)}</span>` : ''}</div></div>`;
    }).join(''), { chips: `<span class="chip info">${up} / ${ms.length} online</span>` });
  }
}
reg('flynnos-inverter', InverterCard, 'EG4 inverter list: PV, AC, temperature, mode, warnings');

/* ================= solar today (computed from PV power history) ================= */
const STEP_MIN = 5;
function pvLoad(card, h, c) {
  const t1 = Date.now(); const d = new Date(); d.setHours(0, 0, 0, 0); const t0 = d.getTime();
  const ids = [1, 2].map((n) => INV(n).pre + 'pv_power').filter((i) => S(h, i));
  if (!ids.length) return null;
  return card.need('pv', async () => {
    const r = await history(h, ids, t0, t1); const n = Math.ceil((t1 - t0) / (STEP_MIN * 60000));
    const per = ids.map((i) => resample(pts(r[i]), t0, t0 + n * STEP_MIN * 60000, n).map(numv));
    const tot = []; for (let k = 0; k < n; k++) { const v = per.map((a) => a[k]).filter((x) => x != null); tot.push(v.length ? v.reduce((p, q) => p + q, 0) : null); }
    return { t0, n, tot };
  }, 180000);
}
function pvChart(data, nowW, W = 384, H = 120, t0h = 6, t1h = 18) {
  const pl = 30; const pr = 6; const pt = 8; const pb = 18; if (!data) return `<div class="empty">loading power history…</div>`;
  const kw = data.tot.map((v) => (v == null ? null : v / 1000)); const peak = Math.max(0, ...kw.filter((x) => x != null)); const max = Math.max(1, Math.ceil(peak));
  const X = (hr) => pl + (hr - t0h) / (t1h - t0h) * (W - pl - pr); const Y = (v) => pt + (1 - v / max) * (H - pt - pb);
  const hr = (k) => (k * STEP_MIN) / 60; const XK = (k) => X(hr(k)); const d = pathOf(kw, XK, Y); const ar = areaOf(kw, XK, Y, Y(0));
  let s = `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="Solar power today"><defs><linearGradient id="ga" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffc247" stop-opacity=".45"/><stop offset="1" stop-color="#ffc247" stop-opacity="0"/></linearGradient></defs>`;
  [0, max / 2, max].forEach((v) => { s += `<line x1="${pl}" x2="${W - pr}" y1="${Y(v)}" y2="${Y(v)}" stroke="#1e2c36"/><text x="${pl - 5}" y="${Y(v) + 3}" text-anchor="end" style="font-size:9px;fill:#5f727d">${v % 1 ? v.toFixed(1) : v}k</text>`; });
  for (let t = Math.ceil(t0h / 2) * 2; t <= t1h; t += 2) s += `<text x="${X(t)}" y="${H - 4}" text-anchor="middle" style="font-size:9px;fill:#5f727d">${fmtHour(t)}</text>`;
  if (d) s += `<path d="${ar}" fill="url(#ga)"/><path d="${d}" fill="none" stroke="#ffc247" stroke-width="1.8" style="filter:drop-shadow(0 0 4px #ffc247)"/>`;
  const nh = (Date.now() - data.t0) / 3600000; if (nh >= t0h && nh <= t1h) {
    s += `<line x1="${X(nh)}" x2="${X(nh)}" y1="${pt}" y2="${H - pb}" stroke="#e8e4d8" stroke-dasharray="2 3"/>`;
    if (nowW != null) s += `<circle cx="${X(nh)}" cy="${Y(Math.min(max, nowW / 1000))}" r="3.5" fill="#ffc247" style="filter:drop-shadow(0 0 5px #ffc247)"/><text x="${X(nh) + (X(nh) > W - 70 ? -6 : 6)}" text-anchor="${X(nh) > W - 70 ? 'end' : 'start'}" y="${pt + 8}" style="font-size:9px;fill:#e8e4d8">NOW</text><text x="${X(nh) + (X(nh) > W - 70 ? -6 : 6)}" text-anchor="${X(nh) > W - 70 ? 'end' : 'start'}" y="${pt + 19}" style="font-size:9px;fill:#ffc247">${pw(nowW).join(' ')}</text>`;
  }
  return s + '</svg>';
}
function pvStats(data) {
  if (!data) return { kwh: null, peak: null };
  let e = 0; let pk2 = 0; data.tot.forEach((v) => { if (v != null) { e += v * STEP_MIN / 60 / 1000; pk2 = Math.max(pk2, v); } });
  return { kwh: e, peak: pk2 };
}
const WX_ICON = { sunny: 'sun', 'clear-night': 'sun', cloudy: 'cloud', partlycloudy: 'cloud', rainy: 'cloud', pouring: 'cloud', snowy: 'snow', fog: 'cloud', windy: 'cloud', lightning: 'bolt', exceptional: 'alert' };
class SolarToday extends FO {
  static defaults = { code: 'PV·03', title: 'Solar today', weather: 'weather.home', sun: 'sensor.sun_next_setting', t0: 6, t1: 18 };
  ids(h, c) { return [1, 2].map((n) => INV(n).pre + 'pv_power').concat([c.weather, c.sun, c.forecast_entity].filter(Boolean)); }
  // the weather strip shows attributes; the day makes yesterday's kWh go at midnight, with PV still 0
  sigx(h, c) { return updatedSig(h, c.weather) + new Date().toDateString(); }
  static css = `.pvtop{display:flex;align-items:flex-end;justify-content:space-between;gap:10px}.pvtop .num{font-size:44px}
.pvbar{height:10px;margin:12px 0 6px;background:rgba(30,44,54,.6);position:relative}.pvbar i{position:absolute;left:0;top:0;bottom:0;background:linear-gradient(90deg,rgba(255,194,71,.4),var(--amber));box-shadow:0 0 12px rgba(255,194,71,.45)}
.socscale{display:flex;justify-content:space-between;gap:6px;font:500 9px var(--mono);letter-spacing:.1em;color:var(--mute);flex-wrap:wrap}
svg.chart{display:block;width:100%;height:auto;margin-top:12px}
.wx{display:flex;align-items:center;gap:12px;margin-top:12px;padding:10px 12px;border:1px solid rgba(255,194,71,.15);background:rgba(255,194,71,.03)}
.wx .ico{width:30px;height:30px;color:var(--amber);filter:drop-shadow(0 0 6px rgba(255,194,71,.6))}.wx .num{font-size:22px}.wx .k{display:grid;gap:3px}.wx .sp{flex:1}`;
  onConnect() { this._ro = new ResizeObserver(() => { const w = Math.round(this.getBoundingClientRect().width / 40); if (w !== this._w) { this._w = w; if (this._hass) this.repaint('w' + w); } }); this._ro.observe(this); }
  onDisconnect() { if (this._ro) this._ro.disconnect(); }
  render(h, c) {
    const data = pvLoad(this, h, c); const st = pvStats(data); const now = sum([1, 2].map((n) => N(h, INV(n).pre + 'pv_power')));
    const fc = c.forecast_entity ? N(h, c.forecast_entity) : null; const [kv] = [st.kwh];
    const wx = S(h, c.weather); const sun = S(h, c.sun); const wt = wx && !gone(wx) ? (wx.attributes.temperature != null ? convT(wx.attributes.temperature, wx.attributes.temperature_unit || tunit(h), tunit(h)) : null) : null;
    const weather = wx && !gone(wx) ? `<div class="wx">${ico(WX_ICON[wx.state] || 'cloud')}<div class="k"><span class="lbl" style="color:var(--amber)">${esc(wx.state.replace(/-/g, ' '))}</span><span class="lbl sm">Cloud ${f(wx.attributes.cloud_coverage)}% · wind ${f(wx.attributes.wind_speed)} ${esc(wx.attributes.wind_speed_unit || '')}</span></div><span class="sp"></span><div style="text-align:right"><span class="num">${wt ? f(wt.v) : '—'}</span><span class="unit">${wt ? esc(wt.u) : ''}</span>${sun && !gone(sun) ? `<div class="lbl sm">Sunset ${hhmm(new Date(sun.state))}</div>` : ''}</div></div>` : '';
    const W = clamp(Math.round(this.getBoundingClientRect().width - 40) || 384, 260, 900);
    return this.frame(`<div class="pvtop"><div><span class="num ${kv == null ? 'na' : 'glow-a'}">${f(kv, 1)}</span><span class="unit">kWh</span></div>
<div style="text-align:right"><div class="lbl sm">Forecast</div>${fc != null ? `<span class="num" style="font-size:22px;color:var(--soft)">${f(fc, 1)}</span><span class="unit">kWh</span>` : `<span class="note" style="color:var(--mute)">needs forecast source</span>`}</div></div>
<div class="pvbar"><i style="width:${fc ? clamp((kv || 0) / fc * 100, 0, 100) : 0}%"></i></div>
<div class="socscale"><span>${fc ? Math.round((kv || 0) / fc * 100) + '% OF FORECAST' : 'FORECAST: LATER TICKET'}</span><span>COMPUTED FROM PV POWER HISTORY</span></div>
${pvChart(data, now, W, 120, c.t0, c.t1)}${weather}`, { cls: 'amber', chips: `<span class="chip warn">PEAK ${st.peak == null ? '—' : pw(st.peak).join(' ')}</span>` });
  }
}
reg('flynnos-solar-today', SolarToday, 'PV energy today (integrated from power history) with a day curve');

/* ================= flynnos-history ================= */
class HistoryCard extends FO {
  static defaults = { mode: 'battery', hours: 24, code: 'BAT·05', height: 210 };
  ids(h, c) { return c.mode === 'battery' ? bankIds(h, c) : (c.series || []).map((s) => s.entity); }
  static css = `svg.chart{display:block;width:100%;height:auto}.leg{display:flex;gap:16px;font:500 10px var(--mono);letter-spacing:.14em;color:var(--mute);text-transform:uppercase;flex-wrap:wrap}.leg span{display:inline-flex;gap:6px;align-items:center}.leg i{width:10px;height:10px;display:inline-block}`;
  onConnect() { this._ro = new ResizeObserver(() => { const w = Math.round(this.getBoundingClientRect().width / 40); if (w !== this._w) { this._w = w; if (this._hass) this.repaint('w' + w); } }); this._ro.observe(this); }
  onDisconnect() { if (this._ro) this._ro.disconnect(); }
  render(h, c) {
    const W = clamp(Math.round(this.getBoundingClientRect().width - 36) || 860, 300, 1400); const H = c.height;
    const t1 = Date.now(); const t0 = t1 - c.hours * 3600000; const n = c.hours * 60 / STEP_MIN;
    let ids = [];
    if (c.mode === 'battery') ids = packIds(h, c).flatMap((p) => [pkId(p, 'power'), pkId(p, 'soc')]); else ids = (c.series || []).map((s) => s.entity);
    /* never extrapolate: null before an entity's first real point and across gaps longer than GAP ms
       (power 30 min, SOC and the rest 3 h, since SOC can sit flat for hours without a new row) */
    const gapFor = (id) => (/_power$/.test(id) ? 30 : /_soc$/.test(id) ? 180 : 60) * 60000;
    const data = this.need('hist', async () => { const r = await history(h, ids, t0, t1); const o = {}; ids.forEach((i) => { o[i] = resample(withTail(pts(r[i]), S(h, i)), t0, t1, n, gapFor(i)).map(numv); }); return o; }, 180000);
    const title = c.title || (c.mode === 'battery' ? `Battery power · last ${c.hours} h` : 'History');
    if (!ids.length) return this.frame(`<div class="empty">nothing to chart</div>`, { title });
    if (!data) return this.frame(`<div class="empty">loading history…</div>`, { title });
    const hl = (i) => fmtTime(new Date(t0 + i * STEP_MIN * 60000));
    const stepX = W < 700 ? 48 : 24;
    if (c.mode === 'battery') {
      const ps = packIds(h, c); const pl = 40; const pr = 40; const pt = 10; const pb = 22;
      const power = Array.from({ length: n }, (_, k) => { const v = ps.map((p) => (data[pkId(p, 'power')] || [])[k]).filter((x) => x != null); return v.length ? v.reduce((a, b) => a + b, 0) / 1000 : null; });
      const soc = Array.from({ length: n }, (_, k) => { const v = ps.map((p) => (data[pkId(p, 'soc')] || [])[k]).filter((x) => x != null); return v.length ? v.reduce((a, b) => a + b, 0) / v.length : null; });
      const pv = power.filter((x) => x != null); if (!pv.length) return this.frame(`<div class="empty">no battery history yet</div>`, { title });
      const max = Math.max(1, Math.ceil(Math.max(...pv))); const min = Math.min(-1, Math.floor(Math.min(...pv)));
      const X = (i) => pl + i / (n - 1) * (W - pl - pr); const Y = (v) => pt + (max - v) / (max - min) * (H - pt - pb); const YS = (p) => pt + (100 - p) / 100 * (H - pt - pb);
      let s = `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="Battery power history"><defs><linearGradient id="gc" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#39e6f0" stop-opacity=".5"/><stop offset="1" stop-color="#39e6f0" stop-opacity=".02"/></linearGradient><linearGradient id="ge" x1="0" y1="1" x2="0" y2="0"><stop offset="0" stop-color="#ff7a1a" stop-opacity=".55"/><stop offset="1" stop-color="#ff7a1a" stop-opacity=".03"/></linearGradient><pattern id="nodata" width="6" height="6" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><line x1="0" y1="0" x2="0" y2="6" stroke="#5f727d" stroke-opacity=".28" stroke-width="1"/></pattern><clipPath id="cpos"><rect x="0" y="0" width="${W}" height="${Y(0)}"/></clipPath><clipPath id="cneg"><rect x="0" y="${Y(0)}" width="${W}" height="${H}"/></clipPath></defs>`;
      for (let v = Math.ceil(min); v <= max; v++) s += `<line x1="${pl}" x2="${W - pr}" y1="${Y(v)}" y2="${Y(v)}" stroke="${v === 0 ? '#33444f' : '#1e2c36'}"/><text x="${pl - 6}" y="${Y(v) + 3}" text-anchor="end" style="font-size:9px;fill:#5f727d">${v > 0 ? '+' : ''}${v}k</text>`;
      [0, 50, 100].forEach((p) => { s += `<text x="${W - pr + 6}" y="${YS(p) + 3}" style="font-size:9px;fill:#c9c4b6;opacity:.6">${p}%</text>`; });
      for (let i = 0; i < n; i += stepX) s += `<line x1="${X(i)}" x2="${X(i)}" y1="${pt}" y2="${H - pb}" stroke="#1e2c36" stroke-opacity=".6"/><text x="${X(i)}" y="${H - 6}" text-anchor="middle" style="font-size:9px;fill:#5f727d">${hl(i)}</text>`;
      const line = pathOf(power, X, Y); const area = areaOf(power, X, Y, Y(0)); const sl = pathOf(soc, X, YS);
      let last = n - 1; while (last > 0 && power[last] == null) last--;
      /* hatch the stretches with no data (before history began, and gaps) so empty reads as "no data", not zero */
      const hatch = runs(power.map((v) => (v == null ? 1 : null))).map(([a, b]) => `<rect x="${X(Math.max(0, a - 0.5)).toFixed(1)}" y="${pt}" width="${Math.max(0, X(Math.min(n - 1, b + 0.5)) - X(Math.max(0, a - 0.5))).toFixed(1)}" height="${H - pt - pb}" fill="url(#nodata)"/>`).join('');
      s += `${hatch}<path d="${area}" fill="url(#gc)" clip-path="url(#cpos)"/><path d="${area}" fill="url(#ge)" clip-path="url(#cneg)"/><path d="${line}" fill="none" stroke="#39e6f0" stroke-width="1.3" clip-path="url(#cpos)" style="filter:drop-shadow(0 0 3px #39e6f0)"/><path d="${line}" fill="none" stroke="#ff7a1a" stroke-width="1.3" clip-path="url(#cneg)" style="filter:drop-shadow(0 0 3px #ff7a1a)"/><path d="${sl}" fill="none" stroke="#e8e4d8" stroke-opacity=".7" stroke-width="1.2"/><circle cx="${X(last)}" cy="${Y(power[last])}" r="4" fill="${power[last] < 0 ? '#ff7a1a' : '#39e6f0'}"/></svg>`;
      return this.frame(s, { title, chips: `<div class="leg"><span><i style="background:var(--cyan)"></i>Charge</span><span><i style="background:var(--ember)"></i>Discharge</span><span><i style="border-top:2px solid var(--bone);height:0;margin-top:4px"></i>SOC %</span></div>` });
    }
    /* lines mode: two axes, percent on the left, temperature on the right (plotted on a 0-100 °C scale, labelled in the house unit) */
    const pl = 36; const pr = 36; const pt = 10; const pb = 22; const X = (i) => pl + i / (n - 1) * (W - pl - pr);
    const ser = (c.series || []).map((sd) => { const raw = data[sd.entity] || []; const s0 = S(h, sd.entity); const from = (s0 && s0.attributes.unit_of_measurement) || ''; const tem = sd.kind === 'temp'; return { ...sd, v: raw.map((x) => (x == null ? null : tem ? convT(x, from || '\u00b0C', '\u00b0C').v : x)) }; });
    let s = `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="History">`;
    const Y = (v) => pt + (1 - v / 100) * (H - pt - pb); [0, 50, 100].forEach((v) => { s += `<line x1="${pl}" x2="${W - pr}" y1="${Y(v)}" y2="${Y(v)}" stroke="#1e2c36"/><text x="${pl - 6}" y="${Y(v) + 3}" text-anchor="end" style="font-size:9px;fill:#5f727d">${v}%</text><text x="${W - pr + 6}" y="${Y(v) + 3}" style="font-size:9px;fill:#ffc247;opacity:.8">${f(convT(v, '\u00b0C', tunit(h)).v)}°</text>`; });
    for (let i = 0; i < n; i += stepX) s += `<line x1="${X(i)}" x2="${X(i)}" y1="${pt}" y2="${H - pb}" stroke="#1e2c36" stroke-opacity=".6"/><text x="${X(i)}" y="${H - 6}" text-anchor="middle" style="font-size:9px;fill:#5f727d">${hl(i)}</text>`;
    ser.forEach((sd) => { const d = pathOf(sd.v.map((v) => (v == null ? null : clamp(v, 0, 100))), X, Y); const col = sd.color === 'amber' ? '#ffc247' : '#39e6f0'; s += `<path d="${d}" fill="none" stroke="${col}" stroke-width="1.5" ${sd.kind === 'temp' ? 'stroke-dasharray="4 4"' : ''} style="filter:drop-shadow(0 0 3px ${col})"/>`; });
    s += '</svg>';
    return this.frame(s, { title, chips: `<div class="leg">${ser.map((sd) => `<span style="color:var(${sd.color === 'amber' ? '--amber' : '--cyan'})"><i style="background:currentColor"></i>${esc(sd.label || sd.entity)}</span>`).join('')}</div>` });
  }
}
reg('flynnos-history', HistoryCard, 'History chart: battery power + SOC, or lines for any entities');

/* ================= flynnos-notices / header ================= */
class NoticesCard extends FO {
  static defaults = { code: 'AT·02', title: 'Needs attention', limit: 8, categories: null };
  ids(h, c) { return Object.keys(h.states).filter((k) => /topology$/.test(k)).concat(bankIds(h, c)).concat([1, 2].flatMap((n) => [INV(n).up, INV(n).pre + 'warning', INV(n).pre + 'fault', INV(n).pre + 'pv_power', INV(n).pre + 'output_power']), [WAN_ID, 'sensor.arcade_cpu_usage', 'sensor.arcade_disk_usage'], Object.keys(h.states).filter((k) => k.startsWith('update.') || FLYNNOS_ID.test(k))); }
  sigx(h, c) { return netSig(h, c); }
  static css = `.nl{display:grid;gap:8px}.n{display:grid;grid-template-columns:auto 1fr;gap:12px;padding:11px 12px;border:1px solid var(--line-2);border-left:2px solid var(--dim);background:rgba(163,181,191,.03)}
.n.warn{border-left-color:var(--amber);background:rgba(255,194,71,.04)}.n.warn .ico{color:var(--amber)}.n.bad{border-left-color:var(--danger);background:rgba(255,77,77,.05)}.n.bad .ico{color:var(--danger)}.n.info .ico{color:var(--dim)}
.n b{display:block;font:500 13.5px/1.3 var(--sans);color:var(--bone)}.n small{display:block;margin-top:2px;font:12px/1.4 var(--sans);color:var(--mute)}`;
  render(h, c) {
    let ns = notices(h, c); if (c.categories) ns = ns.filter((n) => c.categories.includes(n.cat));
    const warn = ns.filter((n) => n.lvl !== 'info').length; const info = ns.length - warn;
    const chips = warn || info ? `<span class="chip ${warn ? 'warn' : 'info'}">${warn} notice${warn === 1 ? '' : 's'} · ${info} info</span>` : `<span class="chip">all clear</span>`;
    const body = ns.length ? `<div class="nl">${ns.slice(0, c.limit).map((n) => `<div class="n ${n.lvl}">${ico(n.lvl === 'info' ? 'info' : 'alert')}<div><b>${esc(n.t)}</b><small>${esc(n.s)}</small></div></div>`).join('')}</div>`
      : `<div class="empty">${ico('shield')}Nothing needs attention</div>`;
    return this.frame(body, { cls: 'amber', chips });
  }
}
reg('flynnos-notices', NoticesCard, 'Notices derived from real entities (inverter warnings, pack spread, updates, WAN)');

class HeaderCard extends FO {
  static defaults = {};
  ids(h, c) { return Object.keys(h.states).filter((k) => /topology$/.test(k)).concat(NoticesCard.prototype.ids.call(this, h, c).concat([INV(1).pre + 'working_mode'])); }
  sigx(h, c) { return netSig(h, c); }
  static css = `h1{font:500 clamp(24px,4.4cqw,40px)/1.15 var(--display);letter-spacing:.01em;color:var(--bone)}h1 span{color:var(--cyan);text-shadow:0 0 18px rgba(57,230,240,.45)}h1 span.w{color:var(--amber);text-shadow:none}h1 span.b{color:var(--danger);text-shadow:none}
.row{display:flex;justify-content:space-between;align-items:flex-end;gap:12px 24px;flex-wrap:wrap}p{margin-top:6px;color:var(--dim);font:14px var(--sans)}.chips{display:flex;gap:8px;flex-wrap:wrap}`;
  render(h, c) {
    const ns = notices(h, c); const bad = ns.filter((n) => n.lvl === 'bad').length; const warn = ns.filter((n) => n.lvl === 'warn').length; const info = ns.length - bad - warn;
    const hr = new Date().getHours(); const g = hr < 5 ? 'Good evening' : hr < 12 ? 'Good morning' : hr < 18 ? 'Good afternoon' : 'Good evening';
    const name = c.name === undefined ? ((h.user && h.user.name) || '').split(' ')[0] : c.name;
    const b = bankModel(h, c); const head = bad ? ['b', `${bad} thing${bad > 1 ? 's' : ''} need attention.`] : warn ? ['w', `${warn} notice${warn > 1 ? 's' : ''}.`] : ['', 'Everything is running.'];
    const bits = []; if (b.soc != null) bits.push(`Bank ${b.w > 20 ? 'charging' : b.w < -20 ? 'discharging' : 'idle'} at ${f(b.soc)}%`); if (b.full) bits.push(`full by ${whenAt(b.full.at, b.full.hrs)}`); else if (b.lasts) bits.push(b.lasts.hrs > LONG_H ? 'lasts > 7 days' : `lasts until ${whenAt(b.lasts.at, b.lasts.hrs)} (${inDur(b.lasts.hrs)})`);
    bits.push(`${warn + bad} notice${warn + bad === 1 ? '' : 's'}${info ? `, ${info} info` : ''}`);
    const mode = [1, 2].map((n) => (S(h, INV(n).pre + 'working_mode') || {}).state).find((x) => x && !gone({ state: x }));
    const wan = S(h, WAN_ID); const eh = eeroHealth(h);
    return `<div class="row"><div><h1>${g}${name ? ', ' + esc(name) : ''}. <span class="${head[0]}">${head[1]}</span></h1><p>${esc(bits.join(' · '))}</p></div>
<div class="chips">${mode ? `<span class="chip">${esc(String(mode).toUpperCase())}</span>` : ''}${gone(wan) ? '<span class="chip warn">WAN UNKNOWN</span>' : wan.state === 'on' && eh && eh.bad.length ? `<span class="chip warn">DEGRADED · ${eh.online}/${eh.total} EEROS</span>` : `<span class="chip ${wan.state === 'on' ? 'info' : 'bad'}">${wan.state === 'on' ? 'ONLINE' : 'WAN DOWN'}</span>`}${warn + bad ? `<span class="chip warn">${warn + bad} NOTICE${warn + bad > 1 ? 'S' : ''}</span>` : ''}</div></div>`;
  }
  getGridOptions() { return { columns: 'full' }; }
}
reg('flynnos-header', HeaderCard, 'Greeting and one-line state of the house');

/* ================= flynnos-energy (overview EN·01) ================= */
class EnergyCard extends FO {
  static defaults = { code: 'EN·01', title: 'Energy', max_kw: 5, link: '/flynnos-home/power' };
  ids(h, c) { return bankIds(h, c).concat([1, 2].flatMap((n) => [INV(n).pre + 'pv_power', INV(n).pre + 'output_power', INV(n).pre + 'inverter_temperature'])); }
  static css = `.top{display:grid;grid-template-columns:180px 1fr;gap:20px;align-items:center}.rw{position:relative;width:170px;height:170px;margin:0 auto}.rw svg{width:100%;height:100%}.rw .cc{position:absolute;inset:0;display:grid;place-content:center;text-align:center}
.rw .num{font-size:42px}.rw sup{font:600 13px var(--display);vertical-align:top;position:relative;top:4px}
.bars{display:grid;gap:14px}.br{display:grid;grid-template-columns:62px 1fr auto;gap:12px;align-items:center}.br .bar{height:8px}.br .v{font:600 18px var(--display);text-align:right;min-width:90px}.br .v small{font:500 10px var(--mono);color:var(--dim);margin-left:3px}
.ticksb{background-image:repeating-linear-gradient(90deg,transparent 0 9px,rgba(7,9,12,.9) 9px 11px)}
.trio{display:grid;grid-template-columns:repeat(3,1fr);margin-top:18px;border-top:1px solid var(--line-2);padding-top:14px;gap:10px}.trio .num{font-size:26px;margin-top:8px;display:block}.trio .sub{display:block;margin-top:6px;font:500 9.5px var(--mono);letter-spacing:.1em;color:var(--mute);text-transform:uppercase}
svg.chart{display:block;width:100%;height:auto;margin-top:6px}
@container (max-width:520px){.top{grid-template-columns:1fr}.trio{grid-template-columns:1fr 1fr}}`;
  onConnect() { this._ro = new ResizeObserver(() => { const w = Math.round(this.getBoundingClientRect().width / 40); if (w !== this._w) { this._w = w; if (this._hass) this.repaint('w' + w); } }); this._ro.observe(this); }
  onDisconnect() { if (this._ro) this._ro.disconnect(); }
  render(h, c) {
    const b = bankModel(h, c); const a = invModel(h, 1, c); const bb = invModel(h, 2, c); const pv = sum([a.pv, bb.pv]); const load = sum([a.out, bb.out]);
    const data = pvLoad(this, h, c); const st = pvStats(data); const max = c.max_kw * 1000;
    const bar = (lab, w, col, cls) => `<div class="br"><span class="lbl" style="color:var(--${cls})">${lab}</span><div class="bar ticksb"><i style="width:${clamp((w || 0) / max * 100, 0, 100)}%;background:var(--${cls});box-shadow:0 0 10px ${col}"></i></div><span class="v">${pw(w).join('<small>') + '</small>'}</span></div>`;
    const chgW = b.w != null && b.w > 0 ? b.w : 0; const disW = b.w != null && b.w < 0 ? -b.w : 0;
    const W = clamp(Math.round(this.getBoundingClientRect().width - 40) || 520, 260, 900);
    return this.frame(`<div class="top"><div class="rw"><svg viewBox="0 0 170 170"><defs>${GLOW}</defs>${ring(85, 85, 62, b.soc, b.w < 0 ? COL.ember : COL.cyan, 8, 48)}</svg><div class="cc"><span class="num ${b.soc == null ? 'na' : 'glow-c'}">${f(b.soc)}<sup>%</sup></span><span class="lbl sm" style="margin-top:6px">Bank</span></div></div>
<div class="bars">${bar('Solar', pv, COL.amber, 'amber')}${disW > 0 ? bar('Discharge', disW, COL.ember, 'ember') : bar('Charge', chgW, COL.cyan, 'cyan')}${bar('Load', load, COL.bone, 'bone')}</div></div>
<div class="trio"><div><span class="lbl sm">${b.full || !b.lasts ? 'Full at' : 'Lasts until'}</span><span class="num ${b.full ? 'glow-c' : b.lasts ? 'glow-e' : 'na'}">${b.full ? whenHtml(b.full.at, b.full.hrs) : b.lasts ? whenHtml(b.lasts.at, b.lasts.hrs) : '—'}</span>${b.full ? `<small class="sub">${inDur(b.full.hrs) || ''}</small>` : b.lasts ? `<small class="sub">${inDur(b.lasts.hrs) || 'at this draw'}</small>` : ''}</div>
<div><span class="lbl sm">PV today</span><span class="num ${st.kwh == null ? 'na' : 'glow-a'}">${f(st.kwh, 1)}<span class="unit">kWh</span></span></div>
<div><span class="lbl sm">Inverters</span><span class="num">${f(a.temp.v)}° · ${f(bb.temp.v)}<span class="unit">${esc(a.temp.u.replace('°', '') || '')}</span></span></div></div>
<div class="lbl sm" style="margin-top:16px;display:flex;justify-content:space-between"><span>Solar · today</span><span class="c-amber">PEAK ${st.peak == null ? '—' : pw(st.peak).join(' ')}</span></div>${pvChart(data, pv, W, 120, 6, 18)}`, { chips: c.link ? `<a class="chip" href="${esc(c.link)}" style="text-decoration:none">LIVE POWER →</a>` : '' });
  }
}
reg('flynnos-energy', EnergyCard, 'Overview energy summary: bank ring, solar/charge/load bars, PV today');

/* ================= flynnos-weather ================= */
class WeatherCard extends FO {
  static defaults = { code: 'WX·03', title: 'Weather', entity: 'weather.home', sun: 'sensor.sun_next_setting' };
  ids(h, c) { return [c.entity, c.sun]; }
  // temperature, wind and cloud are attributes: the state can stay "sunny" all day
  sigx(h, c) { return updatedSig(h, c.entity); }
  static css = `.big{display:flex;align-items:center;gap:18px}.big .ico{width:56px;height:56px;color:var(--amber);filter:drop-shadow(0 0 8px rgba(255,194,71,.6))}.big .num{font-size:60px}
.grid{display:grid;grid-template-columns:1fr 1fr;gap:10px;margin-top:16px}.grid>div{border:1px solid var(--line-2);padding:10px 12px;background:rgba(57,230,240,.03)}.grid .num{font-size:22px;margin-top:6px;display:block}
.fc{display:grid;grid-template-columns:repeat(5,1fr);gap:6px;margin-top:14px;border:1px solid var(--line-2)}.fc>div{text-align:center;padding:10px 4px;border-right:1px solid var(--line-2)}.fc>div:last-child{border-right:0}.fc .ico{width:20px;height:20px;margin:6px auto;color:var(--amber);display:block}.fc .num{font-size:18px}.fc small{display:block;font:500 10px var(--mono);color:var(--mute);margin-top:4px}`;
  onConnect() { this._dirty = true; /* repaint on re-attach, which re-subscribes to the forecast */ }
  onDisconnect() { if (this._unsub) { try { this._unsub(); } catch (e) { /* closed */ } this._unsub = null; this._subd = false; } }
  afterPaint(h, c) {
    if (this._subd || !h.connection || !h.connection.subscribeMessage || !S(h, c.entity)) return; this._subd = true;
    Promise.resolve(h.connection.subscribeMessage((ev) => { this._fc = (ev && ev.forecast) || []; this.repaint('fc' + this._fc.length + (this._fc[0] ? this._fc[0].datetime : '')); }, { type: 'weather/subscribe_forecast', forecast_type: 'daily', entity_id: c.entity }))
      .then((u) => { if (this.isConnected) this._unsub = u; else { try { u(); } catch (e) { /* closed */ } this._subd = false; } }).catch(() => { this._subd = false; });
  }
  render(h, c) {
    const w = S(h, c.entity); if (gone(w)) return this.frame(`<div class="empty">weather entity unavailable<br>${esc(c.entity)}</div>`);
    const a = w.attributes; const tu = tunit(h); const cv = (v) => (v == null ? null : convT(v, a.temperature_unit || tu, tu).v);
    const fc = this._fc || []; const today = fc[0]; const sun = S(h, c.sun);
    return this.frame(`<div class="big">${ico(WX_ICON[w.state] || 'cloud')}<div><span class="num">${f(cv(a.temperature))}</span><span class="unit">${esc(tu)}</span><div class="lbl" style="color:var(--amber);margin-top:6px">${esc(w.state.replace(/-/g, ' '))}</div></div></div>
<div class="grid"><div><span class="lbl sm">Cloud</span><span class="num">${f(a.cloud_coverage)}<span class="unit">%</span></span></div><div><span class="lbl sm">Wind</span><span class="num">${f(a.wind_speed)}<span class="unit">${esc(a.wind_speed_unit || '')}</span></span></div>
<div><span class="lbl sm">Hi / Lo</span><span class="num">${today ? f(cv(today.temperature)) + '° / ' + f(cv(today.templow)) + '°' : '—'}</span></div><div><span class="lbl sm">Sunset</span><span class="num">${sun && !gone(sun) ? hhmm(new Date(sun.state)) : '—'}</span></div></div>
${fc.length > 1 ? `<div class="fc">${fc.slice(1, 6).map((d) => `<div><span class="lbl sm">${esc(new Date(d.datetime).toLocaleDateString([], { weekday: 'short' }).toUpperCase())}</span>${ico(WX_ICON[d.condition] || 'cloud')}<span class="num">${f(cv(d.temperature))}°</span><small>${f(cv(d.templow))}°</small></div>`).join('')}</div>` : `<div class="note" style="margin-top:14px">forecast ${this._subd ? 'loading' : 'unavailable'}</div>`}`,
    { cls: 'amber', chips: `<span class="chip mute">${esc((a.attribution || 'forecast').replace(/^Weather forecast from /, '').split(',')[0])}</span>` });
  }
}
reg('flynnos-weather', WeatherCard, 'Weather entity with 5-day forecast (daily forecast subscription)');

/* ================= flynnos-cameras / favorites ================= */
class CamerasCard extends FO {
  static defaults = { code: 'SE·04', title: 'Security', limit: 6 };
  /* the camera proxy token in entity_picture rotates every few minutes: repaint then, which also refreshes the stills */
  sigx(h, c) { return Object.keys(h.states).filter((k) => k.startsWith('camera.')).slice(0, c.limit).map((k) => (h.states[k].attributes || {}).entity_picture || '').join('|'); }
  ids(h, c) { return Object.keys(h.states).filter((k) => k.startsWith('camera.') || (k.startsWith('event.') && /(motion|ding)/.test(k))).concat(c.gate_entity ? [c.gate_entity] : []); }
  static css = `.top3{display:grid;grid-template-columns:repeat(3,1fr);gap:12px;margin-bottom:14px}.top3>div{border:1px solid var(--line-2);padding:12px 14px;background:rgba(57,230,240,.03)}.top3 .num{font-size:26px;margin:8px 0 4px;display:block}.top3 .ghost{border-style:dashed;opacity:.7}
.cams{display:grid;grid-template-columns:repeat(3,1fr);gap:10px}.cam{position:relative;aspect-ratio:16/10;border:1px solid var(--line);background:linear-gradient(180deg,#0a1217,#060a0d);overflow:hidden}.cam img{width:100%;height:100%;object-fit:cover;display:block;opacity:.9}
.cam .l{position:absolute;left:8px;bottom:6px;font:500 9.5px var(--mono);letter-spacing:.14em;text-transform:uppercase;color:var(--soft);text-shadow:0 0 4px #000}.cam .s{position:absolute;right:8px;top:6px;font:500 9px var(--mono);letter-spacing:.14em;color:var(--dim)}.cam .ico{position:absolute;inset:0;margin:auto;width:28px;height:28px;color:var(--faint)}
@container (max-width:560px){.top3{grid-template-columns:1fr}.cams{grid-template-columns:1fr 1fr}}`;
  render(h, c) {
    const cams = Object.keys(h.states).filter((k) => k.startsWith('camera.')).slice(0, c.limit); const ev = (re) => Object.keys(h.states).filter((k) => k.startsWith('event.') && re.test(k)).map((k) => h.states[k]).filter((s) => !gone(s)).sort((x, y) => (y.state > x.state ? 1 : -1))[0];
    const mo = ev(/motion/); const di = ev(/ding|doorbell/); const gate = c.gate_entity ? S(h, c.gate_entity) : null;
    const t = (s) => (s ? hhmm(new Date(s.state)) : '—');
    const online = cams.filter((k) => !gone(h.states[k])).length;
    return this.frame(`<div class="top3"><div><span class="lbl sm">${ico('motion')} Last motion</span><span class="num ${mo ? 'glow-a' : 'na'}">${t(mo)}</span><span class="sub">${mo ? esc((mo.attributes.friendly_name || '').replace(/ motion$/i, '')) : 'no motion event found'}</span></div>
<div><span class="lbl sm">${ico('bell')} Doorbell</span><span class="num ${di ? '' : 'na'}">${t(di)}</span><span class="sub">${di ? esc((di.attributes.friendly_name || '').replace(/ ding$/i, '')) : 'no doorbell event found'}</span></div>
<div class="${gate ? '' : 'ghost'}"><span class="lbl sm">${ico('gate')} Gates</span><span class="num ${gate ? '' : 'na'}">${gate ? esc(gate.state) : '—'}</span><span class="sub">${gate ? '' : 'No gate sensor linked yet'}</span></div></div>
${cams.length ? `<div class="cams">${cams.map((k) => { const s = h.states[k]; const pic = s.attributes.entity_picture; const src = pic && h.hassUrl ? h.hassUrl(pic) : pic; return `<div class="cam">${ico('cam')}${src && !gone(s) ? `<img src="${esc(src)}" alt="" loading="lazy" onerror="this.remove()">` : ''}<span class="s">${esc(gone(s) ? 'offline' : s.state)}</span><span class="l">${esc(s.attributes.friendly_name || k)}</span></div>`; }).join('')}</div>` : `<div class="empty">no cameras found</div>`}`,
    { chips: `<span class="chip ${online === cams.length && cams.length ? '' : 'warn'}"><span class="dot sm"></span>${online} / ${cams.length} cameras</span>` });
  }
}
reg('flynnos-cameras', CamerasCard, 'Cameras, last motion and doorbell from real entities; gates when linked');

class FavoritesCard extends FO {
  static defaults = { code: 'FV·05', title: 'Favorites', entities: [], placeholders: [] };
  ids(h, c) { return c.entities.map((e) => (typeof e === 'string' ? e : e.entity)); }
  static css = `.fg{display:grid;grid-template-columns:repeat(4,1fr);gap:10px}.fv{border:1px solid var(--line-2);padding:14px;min-height:92px;display:grid;align-content:space-between;gap:10px;background:rgba(57,230,240,.02);cursor:pointer;text-align:left;color:inherit;font:inherit}
.fv:hover{border-color:var(--line)}.fv.on{border-color:rgba(255,194,71,.55);background:rgba(255,194,71,.06)}.fv.on .ico{color:var(--amber)}.fv .ico{width:22px;height:22px;color:var(--dim)}.fv b{display:block;font:600 15px var(--display);letter-spacing:.04em}.fv small{font:500 9.5px var(--mono);letter-spacing:.14em;text-transform:uppercase;color:var(--mute)}.fv.ghost{border-style:dashed;opacity:.55;cursor:default}
@container (max-width:640px){.fg{grid-template-columns:1fr 1fr}}`;
  afterPaint() { this.shadowRoot.querySelectorAll('[data-e]').forEach((el) => el.addEventListener('click', () => { const id = el.dataset.e; const dom = id.split('.')[0]; if (['light', 'switch', 'input_boolean', 'fan'].includes(dom)) this._hass.callService('homeassistant', 'toggle', { entity_id: id }); else this.dispatchEvent(new CustomEvent('hass-more-info', { detail: { entityId: id }, bubbles: true, composed: true })); })); }
  render(h, c) {
    const tiles = c.entities.map((e) => { const o = typeof e === 'string' ? { entity: e } : e; const s = S(h, o.entity); const on = s && s.state === 'on'; const dom = o.entity.split('.')[0];
      const sub = gone(s) ? 'unavailable' : o.sub_entity && !gone(S(h, o.sub_entity)) ? `${S(h, o.sub_entity).state}${S(h, o.sub_entity).attributes.unit_of_measurement || ''}` : s.state;
      return `<button class="fv ${on ? 'on' : ''}" data-e="${esc(o.entity)}">${ico(o.icon || (dom === 'light' ? 'bulb' : dom === 'camera' ? 'cam' : 'server'))}<div><b>${esc(o.name || (s && s.attributes.friendly_name) || o.entity)}</b><small>${esc(o.label ? o.label + ' · ' : '')}${esc(sub)}</small></div></button>`; });
    const gh = c.placeholders.map((p) => `<div class="fv ghost">${ico(p.icon || 'gate')}<div><b>${esc(p.name)}</b><small>not linked</small></div></div>`);
    return this.frame(`<div class="fg">${tiles.concat(gh).join('')}</div>`, { chips: `<span class="chip mute">TAP TO TOGGLE</span>` });
  }
}
reg('flynnos-favorites', FavoritesCard, 'Tap tiles for lights and switches');

/* ================= flynnos-buildings ================= */
class BuildingsCard extends FO {
  static defaults = { from_areas: true, buildings: [] };
  ids(h, c) { return c.buildings.flatMap((b) => [b.temperature, b.humidity, b.power, b.status].concat(b.power_sum || []).filter(Boolean)).concat(this._tempIds || []); }
  areasFromHass(h) {
    if (this._am && this._am.a === h.areas && this._am.e === h.entities && this._am.d === h.devices) return this._am.v;
    const map = {}; const dv = h.devices || {};
    for (const e of Object.values(h.entities)) { const a = e.area_id || (e.device_id && dv[e.device_id] ? dv[e.device_id].area_id : null); if (a) (map[a] = map[a] || []).push(e.entity_id); }
    const v = Object.values(h.areas).map((a) => ({ name: a.name, ents: map[a.area_id] || [] }));
    this._am = { a: h.areas, e: h.entities, d: h.devices, v }; return v;
  }
  static css = `.strip{display:grid;grid-template-columns:repeat(auto-fit,minmax(190px,1fr));gap:14px}.b{position:relative;border:1px solid var(--line);padding:14px 16px;background:linear-gradient(180deg,rgba(13,19,25,.94),rgba(9,13,17,.94));min-height:118px}
.b.ghost{border-style:dashed;border-color:var(--faint);background:rgba(10,15,20,.5)}.b .hd{display:flex;align-items:center;gap:10px;font:600 14px var(--display);letter-spacing:.14em;text-transform:uppercase}.b .hd .ico{color:var(--cyan);width:20px;height:20px}.b.ghost .hd,.b.ghost .hd .ico{color:var(--mute)}
.b .vals{display:flex;justify-content:space-between;align-items:baseline;margin-top:16px}.b .num{font-size:30px}.b .sub{margin-top:12px;display:block;text-transform:uppercase;letter-spacing:.12em}`;
  render(h, c) {
    const areas = !c.from_areas ? [] : h.areas && h.entities ? this.areasFromHass(h) : this.need('areas', async () => { try { const [ar, er, dr] = await Promise.all([h.callWS({ type: 'config/area_registry/list' }), h.callWS({ type: 'config/entity_registry/list' }), h.callWS({ type: 'config/device_registry/list' })]); const dev = {}; dr.forEach((d) => { dev[d.id] = d.area_id; }); const map = {}; er.forEach((e) => { const a = e.area_id || dev[e.device_id]; if (a) (map[a] = map[a] || []).push(e.entity_id); }); return ar.map((a) => ({ name: a.name, ents: map[a.area_id] || [] })); } catch (e) { return []; } }, 600000);
    const tiles = [];
    for (const a of areas || []) {
      const te = a.ents.find((e) => /^sensor\./.test(e) && S(h, e) && S(h, e).attributes.device_class === 'temperature' && !gone(S(h, e)));
      if (!te) continue; const tt = temp(h, te); tiles.push({ name: a.name, t: tt, ents: a.ents.length, icon: /barn/i.test(a.name) ? 'barn' : /shed|shop|utilit/i.test(a.name) ? 'shed' : /caravan|rv|camper/i.test(a.name) ? 'caravan' : 'house' });
    }
    for (const b of c.buildings) {
      const lit = [b.temperature, b.humidity, b.power, b.status].concat(b.power_sum || []).filter(Boolean).some((e) => !gone(S(h, e)));
      const t = b.temperature ? temp(h, b.temperature) : { v: null, u: '' };
      tiles.push({ name: b.name, t, w: b.power_sum ? sum(b.power_sum.map((e) => N(h, e))) : b.power ? N(h, b.power) : null, icon: b.icon || 'house', ghost: !lit, note: b.note });
    }
    if (!tiles.length) tiles.push({ name: 'Buildings', ghost: true, icon: 'house', note: 'Set up HA areas with a temperature sensor, or list buildings in the card config' });
    return `<div class="strip">${tiles.map((x) => `<div class="b ${x.ghost ? 'ghost' : ''}"><div class="hd">${ico(x.icon)}${esc(x.name)}</div>${x.ghost ? `<span class="sub" style="color:var(--amber);opacity:.6">+ ${esc(x.note || 'not linked yet')}</span>` : `<div class="vals">${x.t && x.t.v != null ? `<span class="num">${f(x.t.v)}<span class="unit">${esc(x.t.u)}</span></span>` : '<span class="num na">\u2014</span>'}${x.w != null ? `<span class="num c-cyan" style="font-size:20px">${pw(x.w).join(' ')}</span>` : ''}</div><span class="sub">${x.ents ? x.ents + ' entities in area' : esc(x.note || '')}</span>`}</div>`).join('')}</div>`;
  }
}
reg('flynnos-buildings', BuildingsCard, 'Building strip from HA areas, or a configured list; no made-up numbers');

/* ================= flynnos-gauge / vitals ================= */
function gaugeSVG(o) {
  /* o: {v, min, max, unit, label, sub, warn, crit, dp} ; arc spans -120..+120 degrees */
  const cx = 70; const cy = 76; const r = 54; const span = 240;
  const pt = (deg, rr = r) => [cx + rr * Math.sin(deg * Math.PI / 180), cy - rr * Math.cos(deg * Math.PI / 180)];
  const arc = (a0, a1, rr = r) => { const [x0, y0] = pt(a0, rr); const [x1, y1] = pt(a1, rr); return `M${x0.toFixed(2)},${y0.toFixed(2)} A${rr},${rr} 0 ${a1 - a0 > 180 ? 1 : 0} 1 ${x1.toFixed(2)},${y1.toFixed(2)}`; };
  const has = o.v != null; const p = has ? clamp((o.v - o.min) / (o.max - o.min), 0, 1) : 0;
  const col = !has ? COL.mute : p * 100 >= o.crit ? COL.ember : p * 100 >= o.warn ? COL.amber : COL.cyan;
  const a1 = -span / 2 + p * span; const uid = 'g' + Math.random().toString(36).slice(2, 7);
  let s = `<svg viewBox="0 0 140 112" role="img" aria-label="${esc(o.label)} ${has ? f(o.v, o.dp || 0) + ' ' + esc(o.unit) : 'no data'}"><defs><filter id="${uid}" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="2.2" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>
<path d="${arc(-span / 2, span / 2)}" fill="none" stroke="#1e2c36" stroke-width="6" stroke-linecap="round"/>`;
  for (let i = 0; i <= 24; i++) { const d = -span / 2 + i / 24 * span; const [x0, y0] = pt(d, r + 8); const [x1, y1] = pt(d, r + (i % 6 ? 11 : 14)); s += `<line x1="${x0.toFixed(1)}" y1="${y0.toFixed(1)}" x2="${x1.toFixed(1)}" y2="${y1.toFixed(1)}" stroke="${col}" stroke-opacity="${i / 24 <= p && has ? 0.5 : 0.12}"/>`; }
  if (has && p > 0.005) { const [ex, ey] = pt(a1); s += `<path d="${arc(-span / 2, a1)}" fill="none" stroke="${col}" stroke-width="6" stroke-linecap="round" filter="url(#${uid})"/><circle cx="${ex.toFixed(1)}" cy="${ey.toFixed(1)}" r="3" fill="#e8e4d8"/>`; }
  s += `<text x="${cx}" y="${cy + 6}" text-anchor="middle" style="font:600 28px var(--display);fill:#e8e4d8">${f(o.v, o.dp || 0)}<tspan style="font:500 10px var(--mono);fill:#a3b5bf" dx="2">${esc(o.unit)}</tspan></text></svg>`;
  return `<div class="gauge"><div class="lbl sm" style="text-align:center">${esc(o.label)}</div>${s}<div class="sub" style="text-align:center">${esc(o.sub || '')}</div></div>`;
}
const GAUGE_CSS = `.gauge{min-width:0}.gauge svg{display:block;width:100%;max-width:190px;margin:0 auto;height:auto}`;
function gaugeFromCfg(h, g) {
  const s = S(h, g.entity); const tem = g.kind === 'temp'; let v = null; let unit = g.unit || (s && s.attributes.unit_of_measurement) || ''; let min = g.min == null ? 0 : g.min; let max = g.max == null ? 100 : g.max;
  if (!gone(s)) { v = parseFloat(s.state); if (!Number.isFinite(v)) v = null; }
  if (tem) { const to = tunit(h); if (v != null) v = convT(v, s.attributes.unit_of_measurement || '°C', to).v; min = convT(min, '°C', to).v; max = convT(max, '°C', to).v; unit = to; }
  return { v, min, max, unit, label: g.label || (s && s.attributes.friendly_name) || g.entity, sub: g.sub, warn: g.warn == null ? 70 : g.warn, crit: g.crit == null ? 90 : g.crit, dp: g.dp || 0 };
}
class GaugeCard extends FO {
  static defaults = { min: 0, max: 100, warn: 70, crit: 90 };
  ids(h, c) { return [c.entity]; }
  static css = GAUGE_CSS;
  render(h, c) { return this.frame(gaugeSVG(gaugeFromCfg(h, c))); }
  getGridOptions() { return { columns: 6 }; }
}
reg('flynnos-gauge', GaugeCard, 'Arc gauge with warn/crit thresholds');

class VitalsCard extends FO {
  static defaults = { code: 'SYS·01', title: 'ARCADE vitals', name: 'ARCADE', sub: 'FlynnOS hub',
    cpu: 'sensor.arcade_cpu_usage', temp: 'sensor.arcade_cpu_thermal_0_temperature', mem: 'sensor.arcade_memory_usage', disk: 'sensor.arcade_disk_usage',
    uptime: 'sensor.arcade_uptime', load: 'sensor.arcade_cpu_load', rx: 'sensor.arcade_eth0_rx', tx: 'sensor.arcade_eth0_tx', mem_use: 'sensor.arcade_memory_use', mem_free: 'sensor.arcade_memory_free', disk_used: 'sensor.arcade_disk_used', disk_size: 'sensor.arcade_disk_size' };
  ids(h, c) { return Object.keys(h.states).filter((k) => /topology$/.test(k)).concat([c.cpu, c.temp, c.mem, c.disk, c.uptime, c.load, c.rx, c.tx, c.mem_use, c.mem_free, c.disk_used, c.disk_size, WAN_ID, INV(1).up, INV(2).up].concat(Object.keys(h.states).filter((k) => FLYNNOS_ID.test(k)), packIds(h, c).map((p) => pkId(p, 'soc')))); }
  sigx(h, c) { return netSig(h, c); }
  static css = GAUGE_CSS + `.v{display:grid;grid-template-columns:200px repeat(4,minmax(0,1fr)) 230px;gap:18px;align-items:center}.who h2{font:600 clamp(26px,3.4cqw,40px)/1 var(--display);letter-spacing:.14em;margin:8px 0 10px;text-shadow:0 0 16px rgba(57,230,240,.35)}.who .sub{display:block;line-height:1.7}
.svc{border-left:1px solid var(--line-2);padding-left:18px;display:grid;gap:7px;font:500 12px var(--mono)}.svc div{display:flex;align-items:center;gap:8px}.svc span:last-child{margin-left:auto;color:var(--mute);font-size:10.5px}
@container (max-width:1100px){.v{grid-template-columns:repeat(4,minmax(0,1fr))}.who{grid-column:1/-1}.svc{grid-column:1/-1;border-left:0;border-top:1px solid var(--line-2);padding:14px 0 0}}
@container (max-width:560px){.v{grid-template-columns:1fr 1fr}}`;
  render(h, c) {
    const up = S(h, c.uptime); const ms = up && !gone(up) ? Date.now() - new Date(up.state).getTime() : null; const d = ms != null ? Math.floor(ms / 86400000) : null; const hr = ms != null ? Math.floor(ms % 86400000 / 3600000) : null;
    const g = (e, label, o) => gaugeSVG({ ...gaugeFromCfg(h, { entity: e, label, ...o }) });
    const mu = N(h, c.mem_use); const mf = N(h, c.mem_free); const du = N(h, c.disk_used); const ds = N(h, c.disk_size);
    const svc = [['Home Assistant', true], ['Glances (ARCADE)', !gone(S(h, c.cpu))], ['EG4 reader', [1, 2].some((n) => (S(h, INV(n).up) || {}).state === 'on')], ['Bank reader (batmon)', packIds(h, c).some((p) => pk(h, p, 'soc') != null)]];
    for (const k of flynnosProblems(h)) { const s = h.states[k].state; svc.push([flynnosName(h, k).replace(/ problem$/i, ''), s === 'off', s === 'on' ? 'problem' : 'unknown']); }
    for (const k of Object.keys(h.states)) if (FLYNNOS_ID.test(k) && /_reader_status$/.test(k)) { const s = h.states[k]; svc.push([flynnosName(h, k), s.state === 'ok', gone(s) ? 'unknown' : s.state]); }
    const eero = S(h, WAN_ID); svc.push(['eero WAN', !gone(eero) && eero.state === 'on', gone(eero) ? 'unknown' : 'down']);
    const eh = eeroHealth(h); if (eh) svc.push([`eero mesh ${eh.online}/${eh.total}`, eh.bad.length === 0, eh.bad.length < eh.total ? 'degraded' : 'down']);
    return this.frame(`<div class="v"><div class="who"><span class="lbl sm">${esc(c.sub)}</span><h2>${esc(c.name)}</h2><span class="sub">load ${f(N(h, c.load), 2)}<br>net ↓ ${f(N(h, c.rx), 1)} ↑ ${f(N(h, c.tx), 1)} Mb/s</span></div>
${g(c.cpu, 'CPU', { unit: '%', sub: 'Glances' })}${g(c.temp, 'TEMP', { kind: 'temp', min: 20, max: 100, warn: 70, crit: 90, sub: 'cpu thermal' })}${g(c.mem, 'MEMORY', { unit: '%', sub: mu != null && mf != null ? `${(mu / 1024).toFixed(1)} / ${((mu + mf) / 1024).toFixed(1)} GiB` : '' })}${g(c.disk, 'DISK', { unit: '%', sub: du != null && ds != null ? `${du.toFixed(1)} / ${ds.toFixed(0)} GiB` : '' })}
<div class="svc"><span class="lbl sm">Services · ${svc.length}</span>${svc.map(([n, ok, bad]) => `<div><span class="dot sm ${ok ? '' : bad === 'degraded' ? 'warn' : 'bad'}"></span><span>${esc(n)}</span><span>${ok ? 'ok' : bad || 'down'}</span></div>`).join('')}</div></div>`,
      { chips: `<span class="chip ${up && !gone(up) ? '' : 'bad'}"><span class="dot sm ${up && !gone(up) ? '' : 'bad'}"></span>${up && !gone(up) ? `UP · ${d} D ${String(hr).padStart(2, '0')} H` : 'NOT REPORTING'}</span><span class="chip info">GLANCES${Object.keys(h.states).some((k) => FLYNNOS_ID.test(k) && k.includes('.arcade_') && !gone(h.states[k])) ? ' + FLYNNOS EXPORT' : ''}</span>` });
  }
}
reg('flynnos-vitals', VitalsCard, 'ARCADE vitals: CPU, temperature, memory, disk gauges and service list');

/* ================= flynnos-status-tile ================= */
/* 'Last seen' is when the device was last heard from. An entity's last_updated stands still while its state
   does not change (and the browser never gets a newer last_reported), so a device that is up is judged by the
   newest change of any available entity of the device. Older than SEEN_FRESH proves nothing: show a dash. */
const SEEN_FRESH = 15 * 60e3;
const heard = (s) => s.state === 'on' || (s.state !== 'off' && !gone(s));
/* every entity of the listed entities' devices; without a registry entry, those sharing the id up to its last '_' */
function deviceIds(h, list) {
  const reg = h.entities || {}; const devs = new Set(); const pre = [];
  for (const e of list) { const d = reg[e] && reg[e].device_id; if (d) devs.add(d); else { const o = e.slice(e.indexOf('.') + 1); const i = o.lastIndexOf('_'); if (i > 0) pre.push(o.slice(0, i + 1)); } }
  const out = new Set(list);
  if (devs.size) for (const k in reg) if (devs.has(reg[k].device_id)) out.add(k);
  if (pre.length) for (const k in h.states) { const o = k.slice(k.indexOf('.') + 1); if (pre.some((p) => o.startsWith(p))) out.add(k); }
  return [...out];
}
/* the time a down device stopped: the first point after the last good one, over the tile's own entities
   (history plus the live state). Null when no good state is on record. */
function lastGood(h, list, raw) {
  let best = null;
  for (const e of list) {
    const a = pts(raw[e]); const s = S(h, e);
    if (s) a.push({ t: Math.max(Date.parse(s.last_changed || s.last_updated), a.length ? a[a.length - 1].t : 0), v: s.state });
    let i = a.length - 1; while (i >= 0 && !heard({ state: a[i].v })) i--;
    if (i >= 0 && i + 1 < a.length) best = Math.max(best || 0, a[i + 1].t);
  }
  return best;
}
class StatusTile extends FO {
  static defaults = { icon: 'server', hours: 24 };
  list(h, c) { if (c.autodiscover === 'packs') return packIds(h, c).map((p) => pkId(p, 'soc')); return (c.entities || (c.entity ? [c.entity] : [])); }
  all(c) { return c.tiles ? c.tiles.map((t) => ({ ...StatusTile.defaults, ...t })) : [c]; }
  ids(h, c) { return this.all(c).flatMap((t) => this.list(h, t).concat(t.metric ? [t.metric.entity] : [], t.updating_entity ? [t.updating_entity] : [], t.degraded_if || [], t.mesh ? Object.keys(h.states).filter((k) => /topology$/.test(k)) : [])); }
  sigx(h, c) { return (this.all(c).some((t) => t.mesh) ? netSig(h, c) : '') + this.all(c).map((t, i) => '|' + this.seenUp(h, t, i, this.list(h, t))).join(''); }
  /* the device's entity list is kept until the registry, the tile's list or (no registry) a minute changes it */
  seenIds(h, key, list) {
    const c = this._dev || (this._dev = []); const k = list.join(); const e = c[key]; const now = Date.now();
    if (e && e.k === k && e.reg === h.entities && now - e.t < 60000) return e.v;
    return (c[key] = { k, reg: h.entities, t: now, v: deviceIds(h, list) }).v;
  }
  /* 'Last seen' for a tile that is up; '' when it is down (history answers that, see tile) */
  seenUp(h, c, key, list) {
    if (c.placeholder || !list.some((e) => S(h, e) && heard(S(h, e)))) return '';
    if (c.icon === 'ha') return h.connected === false ? '—' : 'now'; /* Home Assistant is what serves this page */
    let t = 0;
    for (const e of this.seenIds(h, key, list)) { const s = S(h, e); if (!gone(s)) { const u = Date.parse(s.last_updated || s.last_changed); if (u > t) t = u; } }
    const age = Date.now() - t;
    return !t || age > SEEN_FRESH ? '—' : age < 90e3 ? 'now' : ago(t);
  }
  render(h, c) { const ts = this.all(c); if (!c.tiles) return this.tile(h, c, 0); return `<div class="tgrid">${ts.map((t, i) => this.tile(h, t, i)).join('')}</div>`; }
  static css = `.tgrid{display:grid;grid-template-columns:repeat(auto-fill,minmax(270px,1fr));gap:14px}.tile{display:flex;flex-direction:column;gap:12px}.hd{display:flex;align-items:center;gap:12px}.hd .ic{width:36px;height:36px;border:1px solid var(--line);display:grid;place-items:center;color:var(--cyan);background:rgba(57,230,240,.04);flex:none}
.hd h3{font:600 17px var(--display);letter-spacing:.08em}.hd small{display:block;font:500 9.5px var(--mono);letter-spacing:.14em;color:var(--mute);text-transform:uppercase}
.hd .st{margin-left:auto;display:flex;align-items:center;gap:8px;font:600 10.5px var(--mono);letter-spacing:.14em;text-transform:uppercase;white-space:nowrap}
.cells3{display:grid;grid-template-columns:repeat(3,1fr);border-top:1px solid var(--line-2);border-bottom:1px solid var(--line-2)}.cells3>div{padding:10px 12px 10px 0}.cells3>div+div{border-left:1px solid var(--line-2);padding-left:14px}.cells3 .num{font-size:19px;margin-top:6px;display:block}
.slots{display:grid;grid-template-columns:repeat(96,1fr);gap:1px;height:22px}.slots i{background:#1a252d}.slots i.ok{background:var(--cyan);opacity:.85}.slots i.part{background:var(--amber)}.slots i.bad{background:var(--danger);opacity:.85}
.ax{display:flex;justify-content:space-between;font:500 8.5px var(--mono);color:var(--mute)}.det{font:13px var(--sans);color:var(--soft);min-height:18px}
.panel.up .ic{color:var(--cyan)}.panel.degraded{--acc:var(--amber);border-color:rgba(255,194,71,.3)}.panel.degraded .ic{color:var(--amber)}.panel.down{--acc:var(--danger);border-color:rgba(255,77,77,.35)}.panel.down .ic{color:var(--danger)}.panel.updating{--acc:#8aa8ff;border-color:rgba(138,168,255,.3)}.panel.updating .ic{color:#8aa8ff}`;
  tile(h, c, key) {
    const list = this.list(h, c);
    if (c.placeholder || !list.length) return `<section class="panel ghost"><div class="tile"><div class="hd"><div class="ic" style="color:var(--mute)">${ico(c.icon)}</div><div><h3 style="color:var(--mute)">${esc(c.name)}</h3><small>${esc(c.sub || '')}</small></div></div><div class="det c-mute" style="color:var(--amber);opacity:.6;font:500 10.5px var(--mono);letter-spacing:.14em;text-transform:uppercase">+ ${esc(c.note || 'not linked yet')}</div></div></section>`;
    const okOf = (s) => (!s ? false : s.state === 'on' ? true : s.state === 'off' ? false : !gone(s));
    const oks = list.map((e) => okOf(S(h, e))); const nok = oks.filter(Boolean).length;
    const upd = c.updating_entity ? S(h, c.updating_entity) : null; const updating = upd && upd.attributes && upd.attributes.in_progress;
    const deg = (c.degraded_if || []).some((e) => (S(h, e) || {}).state === 'on') || (c.mesh === 'eero' && !!(eeroHealth(h) || { bad: [] }).bad.length);
    const state = updating ? 'updating' : nok === 0 ? 'down' : nok < list.length || deg ? 'degraded' : 'up';
    const lab = { up: 'UP', degraded: 'DEGRADED', down: 'DOWN', updating: 'UPDATING' }[state]; const dc = { up: '', degraded: 'warn', down: 'bad', updating: 'upd' }[state];
    const ses = list.map((e) => S(h, e)).filter(Boolean);
    const lc = ses.length ? Math.max(...ses.map((s) => new Date(s.last_changed || 0).getTime())) : null;
    const ms = c.metric ? S(h, c.metric.entity) : null; const mv = ms && !gone(ms) ? parseFloat(ms.state) : null;
    const t1 = Date.now(); const t0 = t1 - c.hours * 3600000; const n = 96;
    /* HA writes a row only on change, so a quiet-but-healthy sensor must stay "up". A sensor goes grey only after its
       current state has not been reported for 2 h (last_reported); an unavailable state is a row of its own. */
    const stale = (e, now = Date.now()) => { const st = S(h, e); const lr = st ? Date.parse(st.last_reported || st.last_updated || '') : NaN; return /^sensor\./.test(e) && Number.isFinite(lr) && now - lr > 2 * 3600e3 ? lr + 2 * 3600e3 : null; };
    const data = this.need('h' + key, async () => { const r = await history(h, list.slice(0, 8), t0, t1); const slots = list.slice(0, 8).map((e) => { const o = resample(withTail(pts(r[e]), S(h, e)), t0, t1, n); const cut = stale(e); if (cut != null) o.forEach((x, k) => { if (t0 + k * (t1 - t0) / n > cut) o[k] = null; }); return o; }); return { slots, raw: r }; }, 300000);
    let bar = ''; let upPct = null;
    if (data) { let okc = 0; let tot = 0; for (let k = 0; k < n; k++) { const v = data.slots.map((a) => a[k]); if (v.every((x) => x == null)) { bar += '<i></i>'; continue; } const good = v.filter((x) => x != null).map((x) => (x === 'on' ? true : x === 'off' ? false : !(x === 'unavailable' || x === 'unknown'))); const g = good.filter(Boolean).length; tot++; if (g === good.length) { okc++; bar += '<i class="ok"></i>'; } else if (g > 0) { okc += g / good.length; bar += '<i class="part"></i>'; } else bar += '<i class="bad"></i>'; } upPct = tot ? okc / tot * 100 : null; }
    else bar = '<i></i>'.repeat(n);
    let seen = this.seenUp(h, c, key, list);
    if (!seen) { const t = data ? lastGood(h, list.slice(0, 8), data.raw) : null; seen = t ? ago(t) : '—'; }
    return `<section class="panel ${state}"><div class="tile"><div class="hd"><div class="ic">${ico(c.icon)}</div><div><h3>${esc(c.name)}</h3><small>${esc(c.sub || '')}</small></div><span class="st ${state === 'up' ? 'c-cyan' : state === 'degraded' ? 'c-amber' : state === 'down' ? 'c-danger' : ''}" style="${state === 'updating' ? 'color:#8aa8ff' : ''}"><span class="dot sm ${dc}"></span>${lab}</span></div>
<div class="cells3"><div><span class="lbl sm">${c.metric ? esc(c.metric.label) : state === 'up' ? 'Up for' : 'In state'}</span><span class="num ${(c.metric ? mv : lc) == null ? 'na' : ''}">${c.metric ? (mv == null ? '—' : esc(c.metric.format === 'power' ? pw(mv).join(' ') : f(mv, c.metric.dp || 0) + ' ' + (c.metric.unit || ''))) : lc ? ago(lc) : '—'}</span></div>
<div><span class="lbl sm">Last seen</span><span class="num seen ${seen === '—' ? 'na' : ''}">${seen}</span></div><div><span class="lbl sm">24 h up</span><span class="num ${upPct == null ? 'na' : ''}">${upPct == null ? '—' : upPct.toFixed(upPct >= 99.95 ? 0 : 1) + '%'}</span></div></div>
<div class="slots" role="img" aria-label="24 hour availability">${bar}</div><div class="ax"><span>24 h ago</span><span>12 h</span><span>now</span></div><div class="det">${esc(c.detail || '')}</div></div></section>`;
  }
  getGridOptions() { return { columns: 6 }; }
}
reg('flynnos-status-tile', StatusTile, 'Up / Degraded / Updating / Down tile with a 24 h availability bar from history');

/* ================= flynnos-stat ================= */
class StatCard extends FO {
  static defaults = { accent: 'cyan' };
  ids(h, c) { return (c.stats || [c]).flatMap((t) => [t.entity, t.sub_entity].filter(Boolean)).concat((c.stats || [c]).some((t) => t.source) ? Object.keys(h.states).filter((k) => k.startsWith('device_tracker.') || /topology$/.test(k) || k === WAN_ID) : []); }
  static css = `.sg{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:16px}.st{padding:16px 18px;position:relative;border:1px solid var(--line);background:linear-gradient(180deg,rgba(13,19,25,.94),rgba(9,13,17,.94))}.st::before,.st::after{content:"";position:absolute;width:10px;height:10px;border:1px solid var(--cyan)}.st::before{top:-1px;left:-1px;border-right:0;border-bottom:0}.st::after{bottom:-1px;right:-1px;border-left:0;border-top:0}
.st.amber{border-color:rgba(255,194,71,.22)}.st.amber::before,.st.amber::after{border-color:var(--amber)}.st.ghost{border-style:dashed;border-color:var(--faint)}.st.ghost::before,.st.ghost::after{display:none}.st .num{font-size:34px;margin:12px 0 8px;display:block}.st .num small{font:500 12px var(--mono);color:var(--dim);margin-left:4px}.st .sub{text-transform:uppercase;letter-spacing:.12em}`;
  sigx(h, c) { return (c.stats || [c]).some((t) => t.source) ? netSig(h, c) : ''; }
  render(h, c) { return c.stats ? `<div class="sg">${c.stats.map((t) => this.tile(h, { ...StatCard.defaults, ...t })).join('')}</div>` : this.tile(h, c); }
  tile(h, c) {
    let val = null; let unit = c.unit || ''; let sub = c.sub || ''; let wait = false;
    if (c.source) {
      const m = netModel(h, c);
      if (c.source === 'wan') { const w = S(h, WAN_ID); val = gone(w) ? 'Unknown' : w.state === 'on' ? 'Online' : 'Down'; sub = w ? (gone(w) ? 'eero WAN sensor not reporting' : 'eero gateway WAN status') : 'no WAN entity'; }
      else if (!m.live) { wait = true; sub = 'eero reader not running yet'; }
      else if (c.source === 'clients') { const nb = new Set(m.nodes.filter((n) => !n.ok).map((n) => n.id)); const on = m.clients.filter((x) => !nb.has(x.hub)).length; val = on; unit = `/ ${m.clients.length}`; sub = nb.size ? `${m.clients.length - on} last seen on offline eeros` : `${m.nodes.length} eero nodes`; }
      else if (c.source === 'weak') { const w = m.clients.filter((x) => x.sig != null && x.sig <= -70); val = w.length; sub = '≤ −70 dBm'; }
      else if (c.source === 'backhaul' || c.source === 'nodes') { const e = eeroHealth(h) || { online: 0, total: 0, bad: [] }; val = `${e.online} / ${e.total}`; unit = 'eeros online'; sub = e.bad.length ? e.bad.map((n) => `${n.name} ${n.tag.toLowerCase()}`).join(' · ') : 'all nodes reporting green'; }
      else if (c.source === 'busiest') { const b = m.clients.slice().sort((x, y) => (y.tr || 0) - (x.tr || 0))[0]; val = b && b.tr ? b.name : null; sub = b && b.tr ? `${b.tr.toFixed(1)} Mb/s` : 'no usage data'; }
    } else if (c.entity) { const s = S(h, c.entity); if (!gone(s)) { const x = parseFloat(s.state); val = Number.isFinite(x) ? f(x, c.dp || 0) : s.state; unit = unit || s.attributes.unit_of_measurement || ''; } }
    else if (c.value != null) val = c.value;
    const ghost = c.placeholder || wait;
    return `<div class="st ${c.accent === 'amber' ? 'amber' : ''} ${ghost ? 'ghost' : ''}"><span class="lbl sm">${esc(c.label)}</span><span class="num ${val == null ? 'na' : c.accent === 'amber' ? 'glow-a' : 'glow-c'}">${esc(val == null ? '—' : val)}${unit ? `<small>${esc(unit)}</small>` : ''}</span><span class="sub">${esc(c.placeholder ? c.note || 'not linked yet' : sub)}</span></div>`;
  }
  getGridOptions() { return { columns: 6 }; }
}
reg('flynnos-stat', StatCard, 'Stat tile from an entity, a value, or the eero topology');

/* ================= flynnos-panel (frame around stock cards) ================= */
class PanelCard extends FO {
  static defaults = { cards: [] };
  setConfig(c) {
    if (!c) throw new Error('flynnos-panel: config missing'); this._cfg = { ...PanelCard.defaults, ...c }; this._ready = true; this._kids = null;
    this.shadowRoot.innerHTML = `<style>${CSS}.kids{display:grid;gap:12px}</style>${this.frame('<div class="kids"></div>', { chips: (c.chips || []).map((x) => `<span class="chip ${x.tone || ''}">${esc(x.text)}</span>`).join('') })}`;
    (window.loadCardHelpers ? window.loadCardHelpers() : Promise.reject(new Error('no card helpers'))).then((hp) => {
      this._kids = this._cfg.cards.map((k) => { const el = hp.createCardElement(k); if (this._hass) el.hass = this._hass; return el; });
      const box = this.shadowRoot.querySelector('.kids'); this._kids.forEach((k) => box.appendChild(k));
    }).catch((e) => { const box = this.shadowRoot.querySelector('.kids'); if (box) box.innerHTML = `<div class="empty">${esc(e.message)}</div>`; });
  }
  set hass(h) { this._hass = h; setTimeFmt(h); (this._kids || []).forEach((k) => { k.hass = h; }); }
  get hass() { return this._hass; }
}
reg('flynnos-panel', PanelCard, 'Cut-corner frame with a header code around any stock cards');

/* ================= network model + map ================= */
const NET_ICON = (t) => { t = String(t || '').toLowerCase(); return /phone|mobile|tablet/.test(t) ? 'phone' : /laptop|computer|mac|pc/.test(t) ? 'laptop' : /tv|television/.test(t) ? 'tv' : /stick|stream|roku|fire|cast/.test(t) ? 'stick' : /echo|speaker|assistant|alexa/.test(t) ? 'echo' : /camera|doorbell|ring|security/.test(t) ? 'ring' : /light|bulb|plug|switch/.test(t) ? 'bulb' : /router|eero|network|extender|access/.test(t) ? 'eero' : /server|nas|storage|hub/.test(t) ? 'server' : 'chip'; };
/* Reads the eero reader's topology (sensor attributes: nodes, clients, edges). Returns live:false when it is not there. */
function netModel(h, c) {
  const te = (c && c.topology_entity) || Object.keys(h.states).find((k) => k.startsWith('sensor.') && /topology$/.test(k) && h.states[k].attributes && Array.isArray(h.states[k].attributes.nodes));
  const a = te && S(h, te) && S(h, te).attributes;
  if (!a || !Array.isArray(a.nodes)) return { live: false, nodes: [], clients: [] };
  const eb = {}; (Array.isArray(a.edges) ? a.edges : []).forEach((e) => { if (e) eb[e.from] = e; });
  /* topology values come from the eero cloud and from client-chosen hostnames: coerce numbers, stringify names */
  const num = (v) => { const x = Number(v); return v == null || v === '' || !Number.isFinite(x) ? null : x; };
  const str = (v, d) => String(v == null || v === '' ? (d == null ? '' : d) : v);
  const nodes = a.nodes.map((n) => { const st = str(n.status, '').toLowerCase(); return { id: n.id, name: str(n.name, n.id), gw: !!n.gateway, bh: n.backhaul, bars: num(n.mesh_bars), status: n.status, n: num(n.clients), st, ok: st === 'green', tag: st === 'red' || st === 'offline' ? 'OFFLINE' : st === 'yellow' || st === 'orange' ? 'DEGRADED' : 'UNKNOWN', inf: !!(eb[n.id] && eb[n.id].inferred) }; });
  const clients = (Array.isArray(a.clients) ? a.clients : []).map((cl) => { const e = eb[cl.id] || {}; return { id: cl.id, name: str(cl.name, cl.id), type: cl.type, hub: cl.node, sig: num(e.signal_dbm), band: e.band, tr: (num(e.down_mbps) || 0) + (num(e.up_mbps) || 0), meas: num(e.down_mbps) != null || num(e.up_mbps) != null, conn: cl.connection, ip: cl.ip, maker: cl.maker, bars: num(e.bars) }; });
  return { live: true, nodes, clients, edges: a.edges || [], updated: a.updated };
}
/* Mesh health from the topology: a node is online only when its status is exactly green. */
function eeroHealth(h) {
  const m = netModel(h); if (!m.live || !m.nodes.length) return null;
  const bad = m.nodes.filter((n) => !n.ok); return { total: m.nodes.length, online: m.nodes.length - bad.length, bad };
}
/* the topology sensor's state is only a count: watch last_updated so signal and traffic changes repaint too */
const updatedSig = (h, id) => { const s = h.states[id]; return s ? '|' + s.last_updated : ''; };
const netSig = (h, c) => { const te = (c && c.topology_entity) || Object.keys(h.states).find((k) => k.startsWith('sensor.') && /topology$/.test(k)); const s = te && h.states[te]; return s ? '|' + s.last_updated : ''; };
const sigCol = (s) => (s == null ? COL.bone : s >= -60 ? COL.cyan : s >= -70 ? COL.amber : COL.ember);
const rng = (seed) => () => { seed = (seed * 1664525 + 1013904223) % 4294967296; return seed / 4294967296; };
function simulate(W, H, net, hubPos, devs, opt) {
  const r = rng(7); const nodes = []; const fixed = [{ x: net[0], y: net[1], m: 3 }];
  Object.entries(hubPos).forEach(([k, [x, y]]) => fixed.push({ x, y, m: 2, hub: k }));
  devs.forEach((d) => { const [hx, hy] = hubPos[d.hub] || net; const a = Math.atan2(hy - net[1], hx - net[0]) + (r() - 0.5) * 2.4; nodes.push({ d, x: hx + Math.cos(a) * 90, y: hy + Math.sin(a) * 90, vx: 0, vy: 0 }); });
  const K = opt.K; const L = opt.L;
  for (let it = 0; it < 400; it++) {
    const al = 1 - it / 400;
    for (let i = 0; i < nodes.length; i++) {
      const a = nodes[i];
      for (let j = i + 1; j < nodes.length; j++) { const b = nodes[j]; const dx = a.x - b.x; const dy = a.y - b.y; const ex = dx * opt.ax; const d2 = ex * ex + dy * dy + 0.01; if (d2 > 90000) continue; const fo = K / d2; const d = Math.sqrt(dx * dx + dy * dy) + 0.01; a.vx += dx / d * fo; a.vy += dy / d * fo; b.vx -= dx / d * fo; b.vy -= dy / d * fo; }
      fixed.forEach((fx) => { const dx = a.x - fx.x; const dy = a.y - fx.y; const d2 = dx * dx + dy * dy + 0.01; const d = Math.sqrt(d2); const fo = K * fx.m * 1.6 / d2; a.vx += dx / d * fo; a.vy += dy / d * fo; });
      const [hx, hy] = hubPos[a.d.hub] || net; const dx = hx - a.x; const dy = hy - a.y; const d = Math.hypot(dx, dy) + 0.01; const fo = (d - (opt.Lh[a.d.hub] || L)) * 0.06; a.vx += dx / d * fo; a.vy += dy / d * fo;
      const nx = a.x - net[0]; const ny = a.y - net[1]; const nd = Math.hypot(nx, ny) || 1; if (nd < opt.core) { a.vx += nx / nd * 2; a.vy += ny / nd * 2; }
    }
    nodes.forEach((n) => { n.x += n.vx * al * 0.5; n.y += n.vy * al * 0.5; n.vx *= 0.6; n.vy *= 0.6; n.x = clamp(n.x, opt.pad, W - opt.pad); n.y = clamp(n.y, opt.pad, H - opt.pad - 14); });
  }
  return nodes;
}
const pulseL = (x1, y1, x2, y2, c, dur, dl, w) => { const len = Math.hypot(x2 - x1, y2 - y1); return `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="${c}" stroke-width="${w}" stroke-linecap="round" stroke-dasharray="6 ${len + 20}" class="pulse" style="--len:${len + 26};--pd:${dur}s;--dl:-${dl}s;filter:drop-shadow(0 0 4px ${c})"/>`; };

class NetworkMap extends FO {
  static defaults = { code: 'NET·01', title: 'Live network map', gateway_name: 'eero · gateway',
    known: [{ name: 'ARCADE', icon: 'server', entity: 'sensor.arcade_cpu_usage' }, { name: 'Home Assistant', icon: 'ha', entity: 'sensor.sun_next_dawn' }, { name: 'Solar Pi', icon: 'chip', note: 'no entity yet' }] };
  ids(h, c) { return [WAN_ID].concat(c.known.map((k) => k.entity).filter(Boolean), packIds(h, c).map((p) => pkId(p, 'soc')), Object.keys(h.states).filter((k) => /topology$/.test(k) || k.startsWith('device_tracker.'))); }
  static css = `.map{display:block;width:100%;height:auto}.map.portrait{display:none}.map text{font-family:var(--mono)}
@container (max-width:700px){.map.land{display:none}.map.portrait{display:block}}
.float{animation:float var(--fd,7s) ease-in-out infinite alternate;animation-delay:var(--dl,0s)}@keyframes float{from{transform:translate(0,0)}to{transform:translate(var(--fx,2px),var(--fy,-3px))}}
.spinr{transform-box:fill-box;transform-origin:center;animation:spin 30s linear infinite}.spinr.rev{animation-duration:46s;animation-direction:reverse}@keyframes spin{to{transform:rotate(360deg)}}
.pulse{animation:pls var(--pd,2.4s) linear infinite;animation-delay:var(--dl,0s)}@keyframes pls{from{stroke-dashoffset:var(--len)}to{stroke-dashoffset:0}}
.ping{display:none}@keyframes ping{from{transform:scale(1);opacity:.7}to{transform:scale(1.9);opacity:0}}
.dashmove{animation:dm 1.5s linear infinite}@keyframes dm{to{stroke-dashoffset:-30}}
.tg{cursor:pointer;font:500 10px/1 var(--mono);letter-spacing:.14em;text-transform:uppercase;padding:6px 10px;border:1px solid var(--faint);color:var(--mute);background:transparent;display:inline-flex;gap:6px;align-items:center}.tg .ico{width:13px;height:13px}.tg.on{color:var(--c);border-color:color-mix(in srgb,var(--c) 55%,transparent);background:color-mix(in srgb,var(--c) 8%,transparent)}
.maplegend{display:flex;flex-wrap:wrap;gap:8px 22px;padding-top:12px;margin-top:6px;border-top:1px solid var(--line-2);font:500 10px var(--mono);letter-spacing:.14em;color:var(--mute);text-transform:uppercase}.maplegend span{display:inline-flex;align-items:center;gap:8px}.maplegend i{display:inline-block;width:18px;height:2px;background:currentColor;box-shadow:0 0 6px currentColor}
.wait{margin:0 0 10px;padding:9px 12px;border:1px dashed rgba(255,194,71,.4);color:var(--amber);font:500 10.5px var(--mono);letter-spacing:.14em;text-transform:uppercase;background:rgba(255,194,71,.04)}
@media (prefers-reduced-motion:reduce){.pulse{display:none}}`;
  sigx(h, c) { return netSig(h, c); }
  layers() { return this._layers || { wifi: true, ble: true }; }
  afterPaint() { this.shadowRoot.querySelectorAll('.tg').forEach((b) => b.addEventListener('click', () => { const l = { ...this.layers() }; l[b.dataset.l] = !l[b.dataset.l]; this._layers = l; this.repaint(JSON.stringify(l)); })); }
  model(h, c) {
    const m = netModel(h, c); const wan = S(h, WAN_ID);
    if (m.live) {
      const hubs = {}; m.nodes.forEach((n) => { hubs[n.id] = { n: n.name, gw: n.gw, cnt: m.clients.filter((x) => x.hub === n.id).length, bh: n.bh, ok: n.ok, tag: n.tag, inf: n.inf }; });
      const gw = m.nodes.find((n) => n.gw) || m.nodes[0];
      const devs = m.clients.filter((x) => hubs[x.hub]).map((x) => ({ n: x.name, t: NET_ICON(x.type), hub: x.hub, sig: x.conn === 'wired' ? null : x.sig, tr: x.tr || 0, meas: x.meas, off: !hubs[x.hub].ok, last: hubs[x.hub].n, wired: x.conn === 'wired' }));
      const measured = devs.some((d) => !d.off && d.meas && d.tr >= 0.3) && !!(gw && gw.ok);
      return { live: true, hubs, gw: gw && gw.id, devs, ble: [], wan, measured };
    }
    const hubs = { gw: { n: c.gateway_name, gw: true, cnt: c.known.length, ok: true } };
    const devs = c.known.map((k) => { const s = k.entity && S(h, k.entity); return { n: k.name, t: k.icon, hub: 'gw', sig: null, tr: 0, wired: true, nodata: !s || gone(s) }; });
    const ble = packIds(h, c).map((p) => ({ n: `BMS ··${short(p)}`, ok: pk(h, p, 'soc') != null }));
    return { live: false, hubs, gw: 'gw', devs, ble, wan };
  }
  draw(m, W, H, net, hubPos, opt, sfx) {
    const L = this.layers(); const nodes = simulate(W, H, net, hubPos, m.devs, opt); const fs = opt.fs; const gw = hubPos[m.gw];
    let s = `<svg class="map ${opt.p ? 'portrait' : 'land'}" viewBox="0 0 ${W} ${H}" role="img" aria-label="Network map"><defs><filter id="g${sfx}" filterUnits="userSpaceOnUse" x="0" y="0" width="${W}" height="${H}"><feGaussianBlur stdDeviation="3" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter><radialGradient id="rg${sfx}"><stop offset="0" stop-color="#39e6f0" stop-opacity=".18"/><stop offset="1" stop-color="#39e6f0" stop-opacity="0"/></radialGradient></defs>`;
    [120, 240, 360, 480].forEach((r, i) => { s += `<circle cx="${net[0]}" cy="${net[1]}" r="${r}" fill="none" stroke="#1e2c36" stroke-opacity="${0.9 - i * 0.15}" stroke-dasharray="${i % 2 ? '2 6' : 'none'}"/>`; });
    s += `<circle cx="${net[0]}" cy="${net[1]}" r="160" fill="url(#rg${sfx})"/>`;
    const wanUp = gone(m.wan) ? null : m.wan.state === 'on'; const wcol = wanUp === false ? COL.danger : COL.bone;
    s += `<line x1="${net[0]}" y1="${net[1]}" x2="${gw[0]}" y2="${gw[1]}" stroke="${wcol}" stroke-width="3" stroke-opacity=".7" ${wanUp == null ? 'stroke-dasharray="6 6"' : ''}/>`;
    if (wanUp && m.measured) s += pulseL(gw[0], gw[1], net[0], net[1], COL.bone, 1.4, 0, 4);
    let pul = ''; let lines = '';
    Object.entries(hubPos).forEach(([k, [x, y]], i) => {
      if (k === m.gw) return; const hub = m.hubs[k]; const wired = hub.bh === 'ethernet' || hub.bh === 'wired'; const c2 = wired ? COL.bone : COL.cyan;
      const mx = opt.p ? (i % 2 ? x + 200 : x - 200) : (gw[0] + x) / 2 + (i % 2 ? 30 : -30); const my = (gw[1] + y) / 2 + (opt.p ? 0 : (i % 2 ? 40 : -40));
      const bo = !hub.ok; const bc = bo ? COL.ember : c2; const pth = `M${gw[0]},${gw[1]} Q${mx},${my} ${x},${y}`;
      /* backhaul has no measured traffic, so it is never animated: solid/dashed = reported type, dotted = inferred, ember dashed = node not online */
      lines += `<path d="${pth}" fill="none" stroke="${bc}" stroke-width="${hub.inf && !bo ? 1.5 : 2.5}" stroke-opacity="${bo ? 0.3 : hub.inf ? 0.4 : 0.55}" stroke-dasharray="${bo ? '8 6' : hub.inf ? '1 5' : wired ? 'none' : '10 5'}" stroke-linecap="round"/>`;
      if (hub.inf && !bo) lines += `<text x="${(gw[0] + 2 * mx + x) / 4}" y="${(gw[1] + 2 * my + y) / 4 - 6}" text-anchor="middle" style="font-size:${fs - 1.5}px;fill:#5f727d;letter-spacing:.14em">inferred</text>`;
    });
    nodes.forEach((n, i) => {
      const [hx, hy] = hubPos[n.d.hub] || net; const c2 = n.d.off ? COL.ember : n.d.nodata ? COL.mute : sigCol(n.d.sig); const w = n.d.off || !n.d.meas ? 1.2 : 1 + Math.min(4, Math.log10(1 + n.d.tr * 4) * 1.8);
      lines += `<line x1="${hx}" y1="${hy}" x2="${n.x}" y2="${n.y}" stroke="${c2}" stroke-width="${w}" stroke-opacity="${n.d.off ? 0.22 : n.d.sig == null ? 0.5 : 0.45}" ${n.d.nodata || n.d.off ? 'stroke-dasharray="4 4"' : ''}/>`;
      if (!n.d.off && n.d.meas && n.d.tr >= 0.3) pul += pulseL(hx, hy, n.x, n.y, c2, n.d.tr > 10 ? 1.1 : n.d.tr > 1 ? 1.8 : 3, (i * 0.37) % 2, w + 1);
    });
    s += `<g class="layer">${L.wifi ? lines + pul : ''}</g>`;
    if (L.ble && m.ble.length) {
      const yl = nodes.find((n) => n.d.n === 'Home Assistant') || nodes[nodes.length - 1]; const away = Math.atan2(yl.y - gw[1], yl.x - gw[0]);
      s += '<g>'; m.ble.forEach((b, i) => { const a = opt.bleRow ? 0 : away + (i - (m.ble.length - 1) / 2) * 0.36; const R = opt.bleR; const x = opt.bleRow ? 70 + i * 76 : yl.x + Math.cos(a) * R; const y = opt.bleRow ? opt.bleRow + (i % 2 ? 28 : 0) : yl.y + Math.sin(a) * R; const cl = b.ok ? COL.eco : COL.mute;
        s += `<line x1="${yl.x}" y1="${yl.y}" x2="${x}" y2="${y}" stroke="${cl}" stroke-width="1.5" stroke-dasharray="1 4" stroke-linecap="round"/><g transform="translate(${x},${y})"><path d="M0,-9 L8,-4.5 L8,4.5 L0,9 L-8,4.5 L-8,-4.5Z" fill="#07090c" stroke="${cl}" stroke-width="1.2"/><svg x="-6" y="-6" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="${cl}" stroke-width="2" stroke-linecap="round">${ICONS.battery}</svg><text x="${opt.bleRow ? 0 : Math.cos(a) > 0 ? 12 : -12}" y="${opt.bleRow ? (i % 2 ? 24 : -14) : 3.5}" text-anchor="${opt.bleRow ? 'middle' : Math.cos(a) > 0 ? 'start' : 'end'}" style="font-size:${fs - 1.5}px;fill:${cl}">${esc(b.n)}</text></g>`; });
      s += `<text x="${opt.bleRow ? 300 : yl.x + Math.cos(away + 1.25) * (opt.bleR + 30)}" y="${opt.bleRow ? opt.bleRow + 62 : yl.y + Math.sin(away + 1.25) * (opt.bleR + 30) + 24}" text-anchor="middle" style="font-size:${fs - 1.5}px;fill:${COL.eco};letter-spacing:.18em;opacity:.8">BLE · BATMON (ON HOME ASSISTANT)</text></g>`;
    }
    nodes.forEach((n, i) => {
      const off = !!n.d.off; const c2 = off ? COL.ember : n.d.nodata ? COL.mute : sigCol(n.d.sig); const r = opt.nr; const nm = n.d.n.length > 18 ? n.d.n.slice(0, 17) + '…' : n.d.n;
      s += `<g class="float" style="--fd:${5 + i % 5}s;--dl:-${i % 7}s;--fx:${i % 3 - 1}px;--fy:${i % 2 ? 2 : -2}px${off ? ';opacity:.55' : ''}"><circle cx="${n.x}" cy="${n.y}" r="${r}" fill="#0a0f14" stroke="${c2}" stroke-width="1.3" ${n.d.nodata || off ? 'stroke-dasharray="3 3"' : ''}/><svg x="${n.x - r * 0.62}" y="${n.y - r * 0.62}" width="${r * 1.24}" height="${r * 1.24}" viewBox="0 0 24 24" fill="none" stroke="${n.d.sig == null ? (n.d.nodata ? COL.mute : COL.bone) : c2}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">${ICONS[n.d.t] || ICONS.chip}</svg>
<rect x="${n.x - nm.length * fs * 0.31}" y="${n.y + r + 4}" width="${nm.length * fs * 0.62}" height="${fs + 4}" fill="#07090c" fill-opacity=".7"/><text x="${n.x}" y="${n.y + r + fs + 2}" text-anchor="middle" style="font-size:${fs}px;fill:${n.d.nodata ? '#5f727d' : '#c9c4b6'}">${esc(nm)}</text>${off ? `<text x="${n.x}" y="${n.y + r + fs * 2 + 5}" text-anchor="middle" style="font-size:${fs - 2}px;fill:${COL.ember}">last seen on ${esc(String(n.d.last).slice(0, 16))}</text>` : ''}</g>`;
    });
    Object.entries(hubPos).forEach(([k, [x, y]]) => {
      const H2 = m.hubs[k]; const S2 = opt.hs; const nm = H2.n.toUpperCase().slice(0, 22); const hoff = H2.ok === false; const hc = hoff ? COL.ember : '#39e6f0';
      const tagW = (H2.tag || '').length * (fs - 1) * 0.75 + 12;
      s += `<g${hoff ? ' opacity=".7"' : ''}><circle cx="${x}" cy="${y}" r="${S2 * 0.95}" fill="none" stroke="${hc}" stroke-opacity=".35" stroke-dasharray="2 5" ${hoff ? '' : 'class="spinr"'}/><rect x="${x - S2 / 2}" y="${y - S2 / 2}" width="${S2}" height="${S2}" rx="${S2 * 0.32}" fill="#0b1015" stroke="${hc}" stroke-width="1.6" ${hoff ? 'stroke-dasharray="5 4"' : `filter="url(#g${sfx})"`}/><circle cx="${x}" cy="${y}" r="3.5" fill="${hc}" ${hoff ? '' : `filter="url(#g${sfx})"`}/>${hoff ? `<rect x="${x - tagW / 2}" y="${y - S2 / 2 - fs - 12}" width="${tagW}" height="${fs + 5}" fill="#07090c" stroke="${COL.ember}" stroke-width="1"/><text x="${x}" y="${y - S2 / 2 - 7}" text-anchor="middle" style="font-size:${fs - 1}px;fill:${COL.ember};letter-spacing:.14em;font-weight:600">${H2.tag}</text>` : ''}
<rect x="${x - nm.length * fs * 0.48}" y="${y + S2 / 2 + 4}" width="${nm.length * fs * 0.96}" height="${fs * 2 + 14}" fill="#07090c" fill-opacity=".85"/><text x="${x}" y="${y + S2 / 2 + fs + 8}" text-anchor="middle" style="font-size:${fs + 1.5}px;fill:#e8e4d8;letter-spacing:.12em;font-weight:600">${esc(nm)}</text><text x="${x}" y="${y + S2 / 2 + fs * 2 + 11}" text-anchor="middle" style="font-size:${fs - 1.5}px;fill:${hoff ? COL.ember : H2.gw ? '#39e6f0' : '#5f727d'};letter-spacing:.16em">${H2.gw ? 'GATEWAY' : 'NODE'} · ${H2.cnt} ${hoff ? 'LAST SEEN' : m.live ? 'DEV' : 'KNOWN'}</text></g>`;
    });
    const [cx, cy] = net;
    s += `<g><circle cx="${cx}" cy="${cy}" r="44" fill="none" stroke="#e8e4d8" stroke-opacity=".25" stroke-dasharray="1 6" class="spinr rev"/><circle cx="${cx}" cy="${cy}" r="32" fill="#07090c" stroke="${wcol}" stroke-width="1.4"/><svg x="${cx - 17}" y="${cy - 17}" width="34" height="34" viewBox="0 0 24 24" fill="none" stroke="${wcol}" stroke-width="1.2">${ICONS.globe}</svg><circle cx="${cx}" cy="${cy}" r="32" fill="none" stroke="#e8e4d8" class="ping"/>
<text x="${cx}" y="${cy - 54}" text-anchor="middle" style="font-size:${fs + 2}px;fill:#e8e4d8;letter-spacing:.24em;font-weight:600">INTERNET</text><text x="${cx}" y="${cy + 62}" text-anchor="middle" style="font-size:${fs}px;fill:${wanUp === false ? '#ff4d4d' : '#a3b5bf'};letter-spacing:.1em">${wanUp == null ? 'WAN UNKNOWN' : wanUp ? 'WAN ONLINE' : 'WAN DOWN'}</text></g></svg>`;
    return s;
  }
  render(h, c) {
    const m = this.model(h, c); const ids = Object.keys(m.hubs); const gwId = m.gw; const others = ids.filter((i) => i !== gwId);
    const posL = { [gwId]: [330, 330] }; others.forEach((id, i) => { posL[id] = [930, others.length === 1 ? 330 : 175 + i * (315 / Math.max(1, others.length - 1))]; });
    const posP = { [gwId]: [300, 370] }; others.forEach((id, i) => { posP[id] = [300, 760 + i * 260]; });
    const Lh = {}; ids.forEach((id) => { Lh[id] = id === gwId ? 158 : 105; });
    const HP = 1290 + Math.max(0, others.length - 2) * 260 + (m.ble.length ? 0 : -110);
    const svgL = this.draw(m, 1300, 660, [640, 330], posL, { L: 118, Lh, ax: 0.55, K: 3400, core: 120, pad: 46, fs: 10, nr: 15, hs: 40, bleR: 104 }, 'L');
    const svgP = this.draw(m, 600, HP, [300, 80], posP, { L: 104, Lh: Object.fromEntries(ids.map((id) => [id, id === gwId ? 178 : 110])), ax: 0.38, K: 4200, core: 90, pad: 44, fs: 14, nr: 18, hs: 44, bleR: 84, p: 1, bleRow: HP - 110 }, 'P');
    const L = this.layers(); const tg = (k, label, col, icn, on) => `<button class="tg ${on ? 'on' : ''}" data-l="${k}" style="--c:${col}">${ico(icn)}${label}</button>`;
    return this.frame(`${m.live ? '' : `<div class="wait">eero reader not running yet · showing known infrastructure only · no client or signal data yet</div>`}${svgL}${svgP}
<div class="maplegend"><span style="color:var(--cyan)"><i></i>Strong ≥ −60 dBm</span><span style="color:var(--amber)"><i></i>Fair −60..−70</span><span style="color:var(--ember)"><i></i>Weak &lt; −70</span><span style="color:var(--bone)"><i></i>Wired</span><span style="color:var(--eco)"><i style="background:none;border-top:1px dotted currentColor;box-shadow:none"></i>BLE</span><span style="margin-left:auto">${m.live ? 'Thickness = measured traffic' : 'Dashed = no data'}</span></div>${m.live ? `<div class="maplegend" style="border-top:0;padding-top:0;margin-top:0"><span>Pulses = measured traffic · dotted = inferred link</span></div>` : ''}`,
    { chips: `${tg('wifi', 'Wi-Fi', COL.cyan, 'wifi', L.wifi)}${tg('ble', 'BLE', COL.eco, 'bt', L.ble)}` });
  }
}
reg('flynnos-network-map', NetworkMap, 'Network map from the eero reader topology; known infrastructure until it exists');

/* ================= flynnos-device-table ================= */
class DeviceTable extends FO {
  static defaults = { code: 'NET·02', title: 'Device inventory' };
  sigx(h, c) { return netSig(h, c); }
  ids(h, c) { return Object.keys(h.states).filter((k) => /topology$/.test(k) || k.startsWith('device_tracker.')); }
  static css = `.tw{overflow-x:auto}table{width:100%;border-collapse:collapse;font:12.5px/1.3 var(--mono)}th{font:500 9.5px var(--mono);letter-spacing:.18em;text-transform:uppercase;color:var(--mute);text-align:left;padding:8px 10px;border-bottom:1px solid var(--line)}
td{padding:8px 10px;border-bottom:1px solid rgba(30,44,54,.6);color:var(--soft);white-space:nowrap}td.nm{color:var(--bone);font-family:var(--sans);font-weight:500;display:flex;align-items:center;gap:10px}td.nm .ico{color:var(--dim);width:16px;height:16px}
.sig{display:inline-flex;align-items:flex-end;gap:2px;height:12px;margin-right:8px}.sig i{width:3px;background:var(--faint)}.sig i:nth-child(1){height:4px}.sig i:nth-child(2){height:7px}.sig i:nth-child(3){height:10px}.sig i:nth-child(4){height:12px}
.hubtag{font:500 10px var(--mono);letter-spacing:.08em;padding:2px 6px;border:1px solid var(--line-2);color:var(--dim)}
@container (max-width:700px){.hm{display:none}}`;
  render(h, c) {
    const m = netModel(h, c);
    if (!m.live) return this.frame(`<div class="empty">${ico('wifi')}eero reader not running yet<br>clients appear here once it publishes its topology</div>`, { cls: 'ghost', chips: `<span class="chip mute">0 devices</span>` });
    const hub = {}; const offHub = new Set(); m.nodes.forEach((n) => { hub[n.id] = n.name; if (!n.ok) offHub.add(n.id); });
    const rows = m.clients.slice().sort((x, y) => (hub[x.hub] || '').localeCompare(hub[y.hub] || '') || x.name.localeCompare(y.name));
    return this.frame(`<div class="tw"><table><thead><tr><th>Device</th><th class="hm">Maker</th><th>IP</th><th class="hm">eero</th><th class="hm">Band</th><th>Signal</th><th class="hm">Traffic</th></tr></thead><tbody>${rows.map((r) => {
      const col = sigCol(r.sig); const bars = r.sig == null ? 0 : r.sig >= -55 ? 4 : r.sig >= -62 ? 3 : r.sig >= -70 ? 2 : 1;
      return `<tr><td class="nm">${ico(NET_ICON(r.type))}${esc(r.name)}</td><td class="hm">${esc(r.maker || '—')}</td><td>${esc(r.ip || '—')}</td><td class="hm"><span class="hubtag">${esc(hub[r.hub] || '—')}${offHub.has(r.hub) ? ' · offline' : ''}</span></td><td class="hm">${esc(r.band || (r.conn === 'wired' ? 'Wired' : '—'))}</td>
<td>${r.sig == null ? '<span class="c-mute">— wired</span>' : `<span class="sig">${[1, 2, 3, 4].map((i) => `<i style="${i <= bars ? `background:${col};box-shadow:0 0 4px ${col}` : ''}"></i>`).join('')}</span><span style="color:${col}">${r.sig}</span>`}</td><td class="hm">${offHub.has(r.hub) ? 'last seen' : r.tr >= 0.9995 ? r.tr.toFixed(r.tr < 10 ? 1 : 0) + ' Mb/s' : r.tr > 0 ? Math.round(r.tr * 1000) + ' kb/s' : '—'}</td></tr>`; }).join('')}</tbody></table></div>`, { chips: `<span class="chip">${rows.length} devices</span>` });
  }
}
reg('flynnos-device-table', DeviceTable, 'Client inventory from the eero reader topology');

/* ---------- register with the card picker ---------- */
window.customCards = window.customCards || [];
REG.forEach((r) => { if (!window.customCards.some((x) => x.type === r.name)) window.customCards.push({ type: r.name, name: 'FlynnOS ' + r.type, description: r.description }); });
console.info(`%c FLYNNOS %c cards ${VERSION} (${REG.length}) `, 'background:#39e6f0;color:#07090c;font-weight:700', 'background:#0b1015;color:#39e6f0');
export { VERSION };
