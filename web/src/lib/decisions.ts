// The decision register calls (/api/v1/decisions). Read only: the screen shows
// what these return and nothing else. His words and Claude's reading arrive as
// separate fields and are kept separate on screen (RL-18).

import { getJson } from './api';

export type DecisionStatus = 'proposed' | 'discussing' | 'decided' | 'rejected' | 'withdrawn' | 'recorded';

/** The status filters the list takes (`superseded` is worked out by the server). */
export const STATUS_FILTERS: { value: string; label: string }[] = [
  { value: '', label: 'All statuses' },
  { value: 'decided', label: 'Decided' },
  { value: 'discussing', label: 'Being discussed' },
  { value: 'proposed', label: 'Suggested' },
  { value: 'rejected', label: 'Rejected' },
  { value: 'withdrawn', label: 'Withdrawn' },
  { value: 'recorded', label: 'Recorded earlier' },
  { value: 'superseded', label: 'Superseded' },
];

export interface DecisionRef {
  id: string;
  title: string | null;
}

export interface DecisionRow {
  id: string;
  kind: 'decision' | 'legacy';
  title: string | null;
  status: string;
  date: string | null;
  superseded: boolean;
  superseded_by: DecisionRef[];
  supersedes: DecisionRef[];
}

export interface DecisionList {
  total: number;
  truncated: boolean;
  rows: DecisionRow[];
}

export interface Words {
  text: string;
  /** owner, owner_confirmed or relayed; null when the record has none. */
  label: string | null;
  confirmed: boolean;
}

export interface DecisionLink {
  ty: string;
  dir: 'in' | 'out';
  id?: string;
  kind?: string;
  title?: string | null;
  ref?: string;
  /** Made from a mention in some item's text, not linked by anyone. */
  from_text?: boolean;
}

export interface Addendum {
  at: string | null;
  title: string | null;
  body: string | null;
}

export interface Decision extends DecisionRow {
  question: string | null;
  words: Words | null;
  reading: string | null;
  options: string[];
  outcome: string | null;
  body: string | null;
  recorded_text: string | null;
  heading: string | null;
  who: string | null;
  amends: string[];
  addenda: Addendum[];
  source: string | null;
  recorded_by: string;
  recorded_at: number;
  links: DecisionLink[];
}

export function getDecisions(q: string, status: string, signal?: AbortSignal): Promise<DecisionList> {
  const p = new URLSearchParams();
  if (q.trim()) p.set('q', q.trim().slice(0, 100));
  if (status) p.set('status', status);
  const s = p.toString();
  return getJson<DecisionList>(`/decisions${s ? `?${s}` : ''}`, signal);
}

export function getDecision(id: string, signal?: AbortSignal): Promise<Decision> {
  return getJson<Decision>(`/decisions/${encodeURIComponent(id)}`, signal);
}

/** What a status means, in plain words. A suggestion is never called a decision. */
export function statusWords(status: string): string {
  switch (status) {
    case 'decided':
      return 'Decided';
    case 'discussing':
      return 'Being discussed, not decided';
    case 'proposed':
      return 'A suggestion, not decided';
    case 'rejected':
      return 'Rejected';
    case 'withdrawn':
      return 'Withdrawn';
    case 'recorded':
      return 'Recorded earlier';
    default:
      return status;
  }
}

/** Who stands behind the words, from the label the record carries. */
export function wordsLabel(w: Words): string {
  switch (w.label) {
    case 'owner':
      return "Flynn's exact words, as he typed them";
    case 'owner_confirmed':
      return "Flynn's exact words, written by an agent and confirmed by Flynn";
    case 'relayed':
      return 'Said in chat, relayed by Claude. Flynn has not confirmed these words yet.';
    default:
      return 'No label is recorded for these words. Treat them as not confirmed.';
  }
}

/** The link type in words: "sparked" stays "sparked", "relates_to" is "relates to". */
export function linkWords(l: DecisionLink): string {
  const t = l.ty.replace(/_/g, ' ');
  const words = l.dir === 'in' ? `${t} (from)` : t;
  return l.from_text ? `${words} (mention)` : words;
}
