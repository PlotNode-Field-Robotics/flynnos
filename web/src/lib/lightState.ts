// "Light as status": one calm answer to "does anything need a look?", worked
// out from the real answers Home already reads (/home/health, /home/digest)
// and from nothing else (RL-16). Pure code, no DOM and no clock of its own, so
// the tests can walk every state.

import type { DigestResponse, HealthStrip } from './types';

export type LightState = 'ok' | 'needs' | 'stale' | 'unknown';

/** A reading older than this, or an answer that failed, makes the light "stale". */
export const OLD_MS = 5 * 60_000;

export interface LightInput {
  health: HealthStrip | null;
  digest: DigestResponse | null;
  /** The last ask for either answer failed. */
  failed: boolean;
  /** Local time (ms) of the last answer that worked. */
  okAt: number | null;
  now: number;
}

export interface Light {
  state: LightState;
  /** How many things need a look (0 unless state is needs). */
  count: number;
  /** Questions and tasks waiting on Flynn. */
  waiting: number;
  /** Devices that are down or whose key failed. */
  devicesDown: number;
  /** Their names, as the watch list or the device list has them. */
  downNames: string[];
  /** Every one of them is a device of the list (FT-1798). */
  downRecords: boolean;
  /** ARCADE itself says it needs a look. */
  arcadeNeeds: boolean;
  /** The answers are not fresh: the last ask failed, or the last good one is over OLD_MS old. */
  old: boolean;
}

const DEVICE_DOWN = new Set(['down', 'key_failed']);
const DEVICE_OLD = new Set(['stale', 'updating']);

export function deriveLight(i: LightInput): Light {
  // the rules and procedures that wait for his yes are one row
  const waiting = (i.digest?.needs_flynn.total ?? 0) + (i.digest?.proposals ? 1 : 0);
  const arcadeNeeds = i.health?.arcade.state === 'needs';
  const devices = i.health?.devices.targets ?? [];
  const down = devices.filter((d) => DEVICE_DOWN.has(d.state));
  const downNames = down.map((d) => d.name);
  const devicesDown = downNames.length;
  const downRecords = devicesDown > 0 && down.every((d) => d.id.startsWith('DV-'));
  // one with a question waiting is already in `waiting`: counted once
  const asked = down.filter((d) => i.digest?.needs_flynn.rows.some((r) => !r.cleared && r.title?.endsWith(`(up:${d.id})`))).length;
  const count = waiting + (arcadeNeeds ? 1 : 0) + devicesDown - asked;
  const old = i.failed || (i.okAt !== null && i.now - i.okAt > OLD_MS);
  const base = { count, waiting, devicesDown, downNames, downRecords, arcadeNeeds, old };

  if (!i.health && !i.digest) return { ...base, state: 'unknown', count: 0 };
  // a real thing that needs a look outranks "old": it stays amber, and the
  // words say the reading is old where they can (the Line does)
  if (count > 0) return { ...base, state: 'needs' };
  const readingOld = i.health?.arcade.state === 'stale' || devices.some((d) => DEVICE_OLD.has(d.state));
  if (old || readingOld) return { ...base, state: 'stale' };
  // "all quiet" needs both answers and a machine that really reports up
  if (i.health && i.digest && i.health.arcade.state === 'up') return { ...base, state: 'ok' };
  return { ...base, state: 'unknown' };
}

/** The words for the state: what the tab, the sidebar and the Line say. */
export function lightWords(l: Light): string {
  switch (l.state) {
    case 'needs':
      return l.count === 1 ? '1 needs a look' : `${l.count} need a look`;
    case 'stale':
      return 'Readings are old';
    case 'unknown':
      return 'No readings yet';
    default:
      return 'All quiet';
  }
}

/** `count` is the number the tab shows: the notices not cleared, where the caller knows them. */
export function tabTitle(l: Light, place = '', count = l.state === 'needs' ? l.count : 0): string {
  // the screen or record comes first, so tabs can be told apart (FT-2010)
  const name = place ? `${place} · FlynnOS` : 'FlynnOS';
  if (count > 0) return `(${count}) ${name}`;
  if (l.state === 'stale') return `${name} (old readings)`;
  return name;
}

/** The tab icon file and the status-bar tint for each state. */
export const CHROME: Record<LightState, { icon: string; tint: string }> = {
  ok: { icon: '/favicon.svg', tint: '#0e1014' },
  needs: { icon: '/favicon-needs.svg', tint: '#2b2112' },
  stale: { icon: '/favicon-stale.svg', tint: '#181b22' },
  unknown: { icon: '/favicon-unknown.svg', tint: '#0e1014' },
};
