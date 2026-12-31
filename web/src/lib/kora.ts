// Kora's incidents (GET /api/v1/kora/incidents) and the snooze of their phone
// notices. The page shows what these return and nothing else (RL-16).

import { getJson, postJson } from './api';

export interface Incident {
  id: string;
  devices: string[];
  title: string;
  /** The units its events came from, where the record has them. */
  units?: string[];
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

export type Verdict = 'agreed' | 'wrong' | 'noise';

/** One alert: what Kora would have done, as `/kora/would-haves` says it. */
export interface WouldHave {
  id: string;
  device: string;
  issue: string;
  time_ms: number;
  incident?: string | null;
  /** What she would have done: `record:…` only reports. */
  actions?: string[];
  /** Which return of the problem this row is in; absent is the first. */
  occurrence?: number;
  score?: { verdict: string; who: 'flynn' | 'agent' } | null;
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
  alerts: WouldHave[];
  /** The alerts chosen for the person to check, and how many are no longer kept. */
  forYou: WouldHave[];
  forYouGone: number;
  undelivered: Undelivered[];
}

export async function getKora(): Promise<Kora> {
  // the open ones by themselves, so that old open ones are never pushed out
  // by newer closed ones; the others for a link to a problem that is over
  const [open, recent, health, alerts, chosen] = await Promise.all([
    getJson<{ incidents: Incident[]; phone: boolean; undelivered?: Undelivered[] }>('/kora/incidents?open=1&limit=500'),
    getJson<{ incidents: Incident[] }>('/kora/incidents?limit=500'),
    getJson<Health>('/kora/health'),
    getJson<{ would_haves?: WouldHave[] }>('/kora/would-haves?limit=500'),
    getJson<{ would_haves?: WouldHave[]; chosen?: number }>('/kora/for-you'),
  ]);
  const forYou = chosen.would_haves ?? [];
  const names: Record<string, string> = {};
  for (const d of health.devices) if (d.name) names[d.device] = d.name;
  const seen = new Set(open.incidents.map((i) => i.id));
  const incidents = [...open.incidents, ...recent.incidents.filter((i) => !seen.has(i.id))];
  return {
    incidents,
    names,
    phone: open.phone,
    undelivered: open.undelivered ?? [],
    alerts: alerts.would_haves ?? [],
    forYou,
    forYouGone: Math.max(0, (chosen.chosen ?? 0) - forYou.length),
  };
}

/**
 * The alerts of one problem as rows: what each is, in words, and when. The same
 * alert (id and occurrence) is one row. Two that would read the same are told
 * apart by the second, then by a number. `names` adds the device's name, for a
 * problem on several devices.
 */
export function alertLabels(
  rows: WouldHave[],
  names: Record<string, string> | null,
  when: (ms: number) => string,
): { key: string; label: string; row: WouldHave }[] {
  const once = new Map(rows.map((r) => [`${r.id}#${r.occurrence ?? 0}`, r]));
  // one problem may hold both what she would report and the ticket she would
  // open: the same words, two alerts, so each says which it is (FT-2010)
  const ticket = /^(Warn mode: )?Kora would have opened a ticket: /;
  const tickets = [...once.values()].filter((r) => ticket.test(r.issue)).length;
  const both = tickets > 0 && tickets < once.size;
  const list = [...once].map(([key, row]) => {
    const words = row.issue
      .replace(/^Warn mode: /, '')
      .replace(/^Kora would have opened a ticket: /, '')
      .replace(/^Kora: /, '')
      .replace(/^DV-\d+: /, '');
    const named = names ? `${names[row.device] ?? row.device}: ${words}` : words;
    const other = (row.actions ?? []).every((a) => a.startsWith('record:')) ? 'Would report' : 'Would act';
    const what = both ? `${ticket.test(row.issue) ? 'Would open a ticket' : other}: ${named}` : named;
    return { key, row, label: `${what} (${when(row.time_ms)})` };
  });
  const count = (label: string) => list.filter((x) => x.label === label).length;
  const twice = new Set(list.filter((x) => count(x.label) > 1).map((x) => x.key));
  for (const x of list) {
    if (twice.has(x.key)) x.label += `, at second ${new Date(x.row.time_ms).getSeconds()}`;
  }
  const seen = new Map<string, number>();
  for (const x of list) {
    const n = (seen.get(x.label) ?? 0) + 1;
    seen.set(x.label, n);
    if (n > 1) x.label += `, number ${n}`;
  }
  return list;
}

export function markRow(row: WouldHave, verdict: Verdict): Promise<unknown> {
  return postJson('/kora/score', { target: row.id, verdict, occurrence: row.occurrence ?? 0 });
}

/** Take back the person's newest mark of this row. */
export function unmarkRow(row: WouldHave): Promise<unknown> {
  return postJson('/kora/score', { target: row.id, undo: true, occurrence: row.occurrence ?? 0 });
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
