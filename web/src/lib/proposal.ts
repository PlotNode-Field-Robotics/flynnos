// Confirming or rejecting a proposed rule or procedure (FT-483). Only the
// owner may (RL-55), so each one is a fresh passkey check bound to the exact
// ids, the versions shown and, for a procedure, its digest (lib/auth.ts
// asOwner). Matches crates/flynnosd/src/portal_proposal.rs.

import { ApiFailure, Unconfirmed } from './api';
import { asOwner, PlanDiffers, sayError } from './auth';

export interface ProposalFile {
  path: string;
  text: string | null;
  problem?: string | null;
}

export interface Proposal {
  kind: 'rule' | 'procedure';
  id: string;
  v: string;
  code?: string;
  text?: string;
  /** Every other field the confirm covers, hidden characters written out. */
  fields?: { name: string; value: string }[];
  sources?: string;
  /** A procedure: the work a brief names it for. */
  focus_on?: string[];
  /** The text it had when it was last confirmed, for one edited since. */
  earlier_text?: string | null;
  name?: string;
  version?: number;
  digest?: string;
  files?: ProposalFile[];
  replaces: { id: string; state: string; text?: string; files?: ProposalFile[] }[];
  rejectable: boolean;
  /** Why it cannot be confirmed here. */
  blocked?: string | null;
}

export interface Proposals {
  total: number;
  rules: Proposal[];
  procedures: { id: string; name: string; version: number }[];
}

const confirmOp = (p: Proposal) => ({ op: 'confirm', id: p.id, expected_version: p.v, ...(p.digest ? { digest: p.digest } : {}) });

/** Confirm exactly these, on one passkey check. */
export function confirmProposals(list: Proposal[]): Promise<unknown> {
  return asOwner(list.map(confirmOp), 'Flynn confirmed it in the Portal', list.map((p) => p.id));
}

export function rejectProposal(p: Proposal): Promise<unknown> {
  return asOwner({ op: 'void', id: p.id, expected_version: p.v }, 'Flynn rejected it in the Portal', [p.id]);
}

/** What retiring a live rule needs, as the page shows it. */
export interface Retiring {
  v: string;
  safety: boolean;
  scope: string;
  /** The live rule that says it replaces this one. */
  by: string | null;
  /** `by`: who wrote it. */
  rules: { id: string; text: string; strength: string; scope: string; by: string; confirmed: boolean }[];
  /** Only the decisions he decided himself. */
  decisions: { id: string; title: string; by: string }[];
}

export interface ReplacesLive {
  ids: string[];
  /** False while the new rule waits for the switch-over. */
  in_effect: boolean;
}

/** Retire exactly this rule at this version, replaced by `by`, on one passkey check. */
export function retireRule(id: string, v: string, by: string): Promise<unknown> {
  return asOwner({ op: 'retire', id, expected_version: v, by }, 'Flynn retired it in the Portal', [id]);
}

/** What a rule just confirmed says it replaces and leaves live. */
export function replacedBy(p: Proposal): { of: string; replaces: ReplacesLive }[] {
  const ids = p.replaces.filter((r) => r.state === 'live').map((r) => r.id);
  if (p.kind !== 'rule' || ids.length === 0) return [];
  const later = p.fields?.some((f) => f.name === 'goes_live' && f.value === 'on_switch');
  return [{ of: p.id, replaces: { ids, in_effect: !later } }];
}

/** As `sayProposal`; a 403 here is mostly a record that changed during the check. */
export function sayRetire(e: unknown): string {
  if (e instanceof ApiFailure && e.status === 403 && e.code !== 'reauth_required' && e.code !== 'sign_in_required') {
    return 'The check no longer matches what is here now. Nothing was written. Read it again.';
  }
  return sayProposal(e);
}

/** The one line for everything that waits for his yes, for the bell, Home and Now. */
export function proposalWords(p: Proposals): string {
  const what = p.procedures.length === 0 ? 'rule' : p.rules.length === 0 ? 'procedure' : 'rules and procedure';
  const one = p.total === 1;
  return `${p.total} ${what}${one ? '' : 's'} wait${one ? 's' : ''} for your yes`;
}

/** Where the block that holds them is on Home. */
export const RULES_HASH = '#h-rules';

/** What went wrong, in plain words. */
export function sayProposal(e: unknown): string {
  if (e instanceof Unconfirmed) return 'No clear reply came back, so it is not known if it was saved. Reload before you try again.';
  if (e instanceof PlanDiffers) return 'The server planned something else. Nothing was written.';
  if (e instanceof ApiFailure) {
    if (e.code === 'sign_in_required') return 'You are signed out. Nothing was written.';
    if (e.status === 403 && e.code === 'reauth_required') {
      return 'This session was not opened with a passkey. Sign out, sign in with Face ID / Touch ID, then try again. Nothing was written.';
    }
    if (e.status === 409 || e.code === 'conflict') return 'It changed since you opened it. Read it again. Nothing was written.';
    if (e.status === 404 && e.code === 'plan_not_found') return 'The check took too long and was dropped. Try again. Nothing was written.';
    if (e.status === 401 || e.status === 429) return sayError(e);
    return `The server said no (${e.status}). Nothing was written.`;
  }
  return sayError(e);
}
