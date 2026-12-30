// Kora's incidents (GET /api/v1/kora/incidents) and the snooze of their phone
// notices. The page shows what these return and nothing else (RL-16).

import { getJson, postJson } from './api';

export interface Incident {
  id: string;
  devices: string[];
  title: string;
  open: boolean;
  opened_ms: number;
  closed_ms: number | null;
  /** Fixed words, for the kinds the phone is told about. */
  what?: string;
  todo?: string;
  snoozed_until?: number | null;
  /** Part of one notice for several devices. */
  shared_notice?: boolean;
  /** When Home Assistant last took a phone notice about it. */
  alerted_ms: number | null;
  last_ms?: number;
  /** The kinds of problem Kora matched it to. */
  playbooks?: string[];
}

interface Health {
  devices: { device: string; name: string | null }[];
}

export interface Kora {
  incidents: Incident[];
  names: Record<string, string>;
  /** Are phone notices switched on? */
  phone: boolean;
}

export async function getKora(): Promise<Kora> {
  // the open ones by themselves, so that old open ones are never pushed out
  // by newer closed ones; the others for a link to a problem that is over
  const [open, recent, health] = await Promise.all([
    getJson<{ incidents: Incident[]; phone: boolean }>('/kora/incidents?open=1&limit=500'),
    getJson<{ incidents: Incident[] }>('/kora/incidents?limit=500'),
    getJson<Health>('/kora/health'),
  ]);
  const names: Record<string, string> = {};
  for (const d of health.devices) if (d.name) names[d.device] = d.name;
  const seen = new Set(open.incidents.map((i) => i.id));
  const incidents = [...open.incidents, ...recent.incidents.filter((i) => !seen.has(i.id))];
  return { incidents, names, phone: open.phone };
}

/** `hours`: null is as long as it lasts (30 days at most), 0 is tell me again. */
export function snooze(incident: string, hours: number | null): Promise<unknown> {
  return postJson('/kora/snooze', hours === null ? { incident } : { incident, hours });
}

/** One device as `/kora/health` says it. */
export interface Device {
  device: string;
  name: string | null;
  state: string;
  tentacle_version: string | null;
  heartbeat_age_s: number | null;
  collectors_failing?: string[];
  /** Only where the device has a list of what should be running. */
  expected?: { expected: number; running: number; missing: number; unknown: number };
}

export interface Unexplained {
  device: string;
  lines: number;
  new_or_rising: number;
}

/** `recentFull`: the newest-problems answer was full, so older days may be incomplete. */
export async function getDevices(): Promise<{
  devices: Device[];
  incidents: Incident[];
  unexplained: Unexplained[];
  recentFull: boolean;
  oldestRecent: number;
}> {
  const [health, open, recent, unexplained] = await Promise.all([
    getJson<{ devices: Device[] }>('/kora/health'),
    getJson<{ incidents: Incident[] }>('/kora/incidents?open=1&limit=500'),
    getJson<{ incidents: Incident[] }>('/kora/incidents?limit=500'),
    getJson<{ devices: Unexplained[] }>('/kora/unexplained'),
  ]);
  const seen = new Set(open.incidents.map((i) => i.id));
  return {
    devices: health.devices,
    incidents: [...open.incidents, ...recent.incidents.filter((i) => !seen.has(i.id))],
    unexplained: unexplained.devices,
    recentFull: recent.incidents.length >= 500,
    oldestRecent: Math.min(...recent.incidents.map((i) => i.last_ms ?? i.opened_ms)),
  };
}
