// The checkpoints and open loops call (GET /api/v1/loops) and its types. The
// screen shows what this returns and nothing else: no age or count is made up
// in the page (RL-16).

import { getJson } from './api';

/** The latest checkpoint of a project (or of no project). */
export interface LoopCheckpoint {
  id: string;
  summary: string | null;
  done: string[];
  decided: string[];
  next: string[];
  blocked: string[];
  /** Who wrote it (an agent name). */
  by: string;
  by_kind: string | null;
  at_ms: number;
  /** How many checkpoints this project has written (they are append-only). */
  count: number;
}

export interface OpenLoop {
  id: string;
  text: string | null;
  /** Who owes it: owner, agent:<name> or a note. */
  owes: string | null;
  /** The item it is about, when it names one that can be shown. */
  item: string | null;
  opened_ms: number;
  /** Real time since it was opened, in milliseconds (never below 0). */
  age_ms: number;
}

export interface LoopList {
  total: number;
  more: boolean;
  /** Oldest first. */
  rows: OpenLoop[];
}

export interface LoopProject {
  id: string;
  name: string | null;
  status: string | null;
  checkpoint: LoopCheckpoint | null;
  loops: LoopList;
}

/** GET /api/v1/loops */
export interface LoopsResponse {
  now_ms: number;
  head: number;
  loops_total: number;
  projects_total: number;
  projects: LoopProject[];
  no_project: { checkpoint: LoopCheckpoint | null; loops: LoopList };
}

export function getLoops(signal?: AbortSignal): Promise<LoopsResponse> {
  return getJson<LoopsResponse>('/loops', signal);
}

/** "3 days", "5 hours", "12 minutes", "under a minute": an age from milliseconds. */
export function ageWords(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return 'under a minute';
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} minute${m === 1 ? '' : 's'}`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h} hour${h === 1 ? '' : 's'}`;
  const d = Math.floor(h / 24);
  return `${d} day${d === 1 ? '' : 's'}`;
}

/** Who owes a loop, in words: `owner` is Flynn, `agent:x` is the agent x. */
export function owesWords(owes: string | null): string {
  if (!owes) return 'No owner named';
  if (owes === 'owner') return 'Owed by Flynn';
  if (owes.startsWith('agent:')) return `Owed by ${owes.slice(6) || 'an agent'}`;
  return `Owed by ${owes}`;
}
