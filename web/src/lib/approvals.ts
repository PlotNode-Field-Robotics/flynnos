// The physical OK page's calls (/api/v1/approvals, Portal stage 11). The
// server draws everything from the stored record; the page sends only the
// record id and, to decide, one fresh passkey answer over that decision's
// challenge. Nothing here stores or logs a challenge or an answer.

import { ApiFailure, getJson, postJson } from './api';
import type { ApprovalsList, DecisionReply, OpenedApprovalReply, RequestOptionsReply } from './types';
import { getAssertion, passkeysSupported } from './webauthn';

/** The one shape of a record id: four dot-separated groups of eight hex digits. */
export const APPROVAL_ID = /^[0-9a-f]{8}(\.[0-9a-f]{8}){3}$/;

export function approvalHref(id: string): string {
  return `/approve/${id}`;
}

export function listApprovals(signal?: AbortSignal): Promise<ApprovalsList> {
  return getJson<ApprovalsList>('/approvals', signal);
}

export function openApproval(id: string): Promise<OpenedApprovalReply> {
  return postJson<OpenedApprovalReply>(`/approvals/${id}/open`);
}

/** Face ID over the decision's own challenge, then the answer. */
export async function decide(
  id: string,
  which: 'approve' | 'deny',
  opts: RequestOptionsReply,
): Promise<DecisionReply> {
  if (!passkeysSupported()) throw new DOMException('no passkeys here', 'NotSupportedError');
  const out = await getAssertion(opts);
  return postJson<DecisionReply>(`/approvals/${id}/${which}`, {
    assertion: { challenge_id: opts.challenge_id, ...out },
  });
}

/** A plan value as plain text, exactly as the plan carries it. */
export function showValue(v: unknown): string {
  if (v === undefined || v === null) return 'none';
  if (typeof v === 'string') return v;
  return JSON.stringify(v);
}

/** Plain words for what went wrong. Never shows a code or a stack. */
export function sayApprovalError(e: unknown): string {
  if (e instanceof DOMException) {
    if (e.name === 'NotAllowedError' || e.name === 'AbortError') {
      return 'Cancelled, or Face ID timed out. Nothing changed. You can try again while the time lasts.';
    }
    if (e.name === 'NotSupportedError' || e.name === 'SecurityError') {
      return 'This browser cannot do the Face ID check here. Open this page in Safari on the iPhone.';
    }
    return 'This device could not do the Face ID check. Nothing changed.';
  }
  if (e instanceof ApiFailure) {
    switch (e.code) {
      case 'not_approval_device':
        return 'Only the iPhone set up for approvals can approve or deny this. Open the link on that iPhone.';
      case 'expired':
        return 'This request ran out of time. Nothing will run. The agent has to ask again.';
      case 'wrong_state':
        return 'This request was already decided, or it was used. Nothing more can be done here.';
      case 'too_many_tries':
        return 'Too many checks failed, so the request was turned down. Nothing will run.';
      case 'failed':
        return 'That Face ID answer was not accepted. Nothing changed. Try again.';
      case 'not_found':
        return 'There is no such request. It may have been cleared.';
      case 'plan_damaged':
        return 'The stored plan no longer matches what was signed for, so it cannot be approved. Nothing will run.';
      case 'approvals_unavailable':
        return 'The server cannot read its approvals right now. Nothing changed.';
      default:
        return `The server said no (${e.status}). Nothing changed.`;
    }
  }
  return 'Cannot reach the server. Nothing changed.';
}
