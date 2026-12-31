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
}

/** A notice that was due and could not be sent. */
export interface Undelivered {
  incident: string;
  title: string;
  since_ms: number;
}

interface Health {
  devices: { device: string; name: string | null }[];
}

export interface Kora {
  incidents: Incident[];
  names: Record<string, string>;
  /** Are phone notices switched on? */
  phone: boolean;
  undelivered: Undelivered[];
}

export async function getKora(): Promise<Kora> {
  // the open ones by themselves, so that old open ones are never pushed out
  // by newer closed ones; the others for a link to a problem that is over
  const [open, recent, health] = await Promise.all([
    getJson<{ incidents: Incident[]; phone: boolean; undelivered?: Undelivered[] }>('/kora/incidents?open=1&limit=500'),
    getJson<{ incidents: Incident[] }>('/kora/incidents?limit=500'),
    getJson<Health>('/kora/health'),
  ]);
  const names: Record<string, string> = {};
  for (const d of health.devices) if (d.name) names[d.device] = d.name;
  const seen = new Set(open.incidents.map((i) => i.id));
  const incidents = [...open.incidents, ...recent.incidents.filter((i) => !seen.has(i.id))];
  return { incidents, names, phone: open.phone, undelivered: open.undelivered ?? [] };
}

/** `hours`: null is as long as it lasts (30 days at most), 0 is tell me again. */
export function snooze(incident: string, hours: number | null): Promise<unknown> {
  return postJson('/kora/snooze', hours === null ? { incident } : { incident, hours });
}
