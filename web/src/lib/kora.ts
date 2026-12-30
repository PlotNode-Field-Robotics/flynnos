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
  /** When Home Assistant last took a phone notice about it. */
  alerted_ms: number | null;
}

interface Health {
  devices: { device: string; name: string | null }[];
}

export async function getKora(): Promise<{ incidents: Incident[]; names: Record<string, string> }> {
  const [list, health] = await Promise.all([
    getJson<{ incidents: Incident[] }>('/kora/incidents?limit=500'),
    getJson<Health>('/kora/health'),
  ]);
  const names: Record<string, string> = {};
  for (const d of health.devices) if (d.name) names[d.device] = d.name;
  return { incidents: list.incidents, names };
}

/** `hours`: null is until it clears, 0 is tell me again. */
export function snooze(incident: string, hours: number | null): Promise<unknown> {
  return postJson('/kora/snooze', hours === null ? { incident } : { incident, hours });
}
