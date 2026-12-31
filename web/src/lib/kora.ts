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

/** The old list: what Kora noted in the logs. */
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

/** One thing that is wrong now: only what may go to the phone (the server's rule). */
export interface Wrong {
  key: string;
  incident: string;
  who: string;
  what: string;
  /** The one short thing to do. */
  first: string;
  todo: string;
  since_ms: number;
  snoozed_until: number | null;
}

/** One notice Home Assistant took. */
export interface Alert {
  id: string;
  incident: string;
  who: string;
  what: string;
  at_ms: number;
  since_ms: number;
  ongoing: boolean;
  ended_ms: number | null;
  /** The end shows the problem gone, not only its lines stopping. */
  cleared: boolean;
  late: boolean;
  worth: boolean | null;
}

export interface KoraPage {
  now_ms: number;
  /** The newest word from any device. */
  heard_ms: number | null;
  ingest: 'on' | 'off';
  phone: boolean;
  wrong: Wrong[];
  alerts: Alert[];
  /** `YYYY-MM-DD`. */
  decide_on: string;
  undelivered: Undelivered[];
}

export function getPage(): Promise<KoraPage> {
  return getJson<KoraPage>('/kora/page');
}

/** `null` takes the mark back. */
export function markAlert(id: string, worth: boolean | null): Promise<unknown> {
  return postJson('/kora/alert', { id, worth });
}

/** Older than this, the devices' last word proves nothing about now. */
const HEARD_OLD_MS = 15 * 60_000;
/** Older than this, what the page holds proves nothing about now. */
const READ_OLD_MS = 5 * 60_000;

/**
 * The one status line. It says fine only for a fresh answer, from a server
 * that is taking data, with a recent word from a device and nothing wrong.
 */
export function statusOf(
  page: KoraPage | null,
  failed: boolean,
  readAgoMs: number,
): { text: string; trouble: boolean; fine: boolean } {
  const say = (text: string, trouble = true, fine = false) => ({ text, trouble, fine });
  if (!page) return failed ? say('Can\u2019t read Kora') : say('Loading', false);
  if (failed || readAgoMs > READ_OLD_MS) return say('Can\u2019t reach Kora. This is out of date');
  if (page.ingest !== 'on') return say('Kora is not taking new data');
  if (page.heard_ms === null) return say('No word from your devices');
  if (page.now_ms - page.heard_ms + readAgoMs > HEARD_OLD_MS) return say('Kora\u2019s data is old');
  const need = page.wrong.filter((w) => w.snoozed_until === null).length;
  if (need) return say(need === 1 ? '1 thing needs you' : `${need} things need you`);
  // told on the phone, quiet since, and not known to be over
  const listed = new Set(page.wrong.map((w) => `${w.who}\n${w.what}`));
  const maybe = page.alerts.filter((a) => a.ongoing && !listed.has(`${a.who}\n${a.what}`)).length;
  if (maybe) return say(maybe === 1 ? '1 thing may still be wrong' : `${maybe} things may still be wrong`);
  if (page.wrong.length) return say(`Nothing new. ${page.wrong.length} snoozed`, false);
  if (page.undelivered.length) return say('Phone notices are not getting through');
  return say('All good', false, true);
}

/** How long an alert's problem lasted, as far as can be told. */
export function lasted(a: Alert, nowMs: number, age: (ms: number) => string): string {
  if (a.late) return 'over before the notice was sent';
  if (a.ongoing) return `still going, ${age(nowMs - a.since_ms)}`;
  if (a.ended_ms === null) return 'over';
  return a.cleared ? `lasted ${age(a.ended_ms - a.since_ms)}` : `not seen again after ${age(a.ended_ms - a.since_ms)}`;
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
