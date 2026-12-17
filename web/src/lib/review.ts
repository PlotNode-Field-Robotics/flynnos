// The Review stack calls (/api/v1/review). The screen shows what the server
// returns and nothing else: no card is made up here, and a decision is
// recorded on the server as Flynn on the Portal (the writer comes from the
// session, never from this page).

import { getJson, postJson } from './api';

/** One fact on a card, as the server wrote it (text only, never HTML). */
export interface ReviewFact {
  label: string;
  value: string;
}

/** One thing waiting for a yes or a no. */
export interface ReviewCard {
  id: string;
  kind: string;
  title: string;
  facts: ReviewFact[];
  note: string | null;
  /** How sure the assessor was, 0 to 1; null when nobody assessed it. */
  confidence: number | null;
  /** Why they were that sure. */
  why: string | null;
  assessed_by: string | null;
  proposed_by: string;
  /** The version the card was read at: the decision is only valid for it. */
  v: string;
  /** Flynn asked a question and nothing has changed since. */
  asked: boolean;
}

export interface ReviewStack {
  head: number;
  total: number;
  asked: number;
  items: ReviewCard[];
}

export type Decision = 'confirm' | 'reject' | 'ask';

export interface ActResult {
  ok: boolean;
  action: Decision | 'undo';
  id?: string;
  /** What undo takes; present when the write can be undone. */
  receipt?: string;
}

/** The server's undo window is 15 minutes; the page stops offering it a little early. */
export const UNDO_MS = 15 * 60 * 1000 - 10_000;

export function getStack(signal?: AbortSignal): Promise<ReviewStack> {
  return getJson<ReviewStack>('/review', signal);
}

const newKey = () => `portal-rev-${crypto.randomUUID()}`;

/** Confirm, reject (with an optional reason) or ask (with an optional question). */
export function decide(card: ReviewCard, action: Decision, text: string): Promise<ActResult> {
  const t = text.trim();
  const body: Record<string, string> = { id: card.id, action, idempotency_key: newKey() };
  if (action !== 'ask') body.expected_version = card.v;
  if (t && action === 'reject') body.reason = t;
  if (t && action === 'ask') body.question = t;
  return postJson<ActResult>('/review/act', body);
}

/** Put back what the last confirm or reject did, from its receipt. */
export function undo(receipt: string): Promise<ActResult> {
  return postJson<ActResult>('/review/act', { action: 'undo', receipt, idempotency_key: newKey() });
}
