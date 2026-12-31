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
