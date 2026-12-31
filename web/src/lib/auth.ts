// The sign-in, enrol and security calls (/api/v1/auth). Each function does
// whole steps (begin, passkey prompt, finish) and returns plain results; the
// screens only show them. Nothing here ever logs or stores a link or a
// credential.

import { ApiFailure, confirmed, getJson, postJson } from './api';
import { newKey } from './bulk';
import type {
  CommandEnvelope,
  CreationOptionsReply,
  ExtAuthorizeParams,
  ExtAuthorizeReply,
  RequestOptionsReply,
  SecurityPage,
} from './types';
import { createAttestation, getAssertion, passkeysSupported } from './webauthn';
import { dropHeldDraft } from './notes';

const A = '/auth';

/** No begin call is spent on a browser that cannot do the passkey step. */
function needPasskeys() {
  if (!passkeysSupported()) throw new DOMException('no passkeys here', 'NotSupportedError');
}

/** Sign in with a passkey (discoverable: no name is typed). */
export async function signIn(): Promise<void> {
  needPasskeys();
  const opts = await postJson<RequestOptionsReply>(`${A}/signin/begin`);
  const out = await getAssertion(opts);
  await postJson(`${A}/signin/finish`, { challenge_id: opts.challenge_id, ...out });
}

/**
 * Make the first passkey (or a recovery one) from an enrol link. The link goes
 * in the body of these two calls and nowhere else.
 */
export async function enrol(link: string, label: string): Promise<void> {
  needPasskeys();
  const opts = await postJson<CreationOptionsReply>(`${A}/enrol/begin`, { link });
  const out = await createAttestation(opts);
  await postJson(`${A}/enrol/finish`, { link, challenge_id: opts.challenge_id, label, ...out });
}

/** A fresh passkey check, good for one add or revoke (the server uses it up). */
export async function reauth(): Promise<void> {
  needPasskeys();
  const opts = await postJson<RequestOptionsReply>(`${A}/reauth/begin`);
  const out = await getAssertion(opts);
  await postJson(`${A}/reauth/finish`, { challenge_id: opts.challenge_id, ...out });
}

/** The plan would change other items than the person was shown. Nothing was asked or written. */
export class PlanDiffers extends Error {}

/**
 * One owner-only change (the owner step-up, /api/v1/owner): the server plans
 * exactly this op, the passkey check is for that plan and nothing else, and
 * the plan is applied. The server refuses every op but its few. With `shown`
 * (the ids the person was told it changes), a plan for any other set throws
 * `PlanDiffers` before the passkey check. `recheck` runs after the plan is
 * made and before the passkey check, gets the plan's answer, and throws to
 * stop it. Answers what the
 * apply answered.
 */
export async function asOwner<R = unknown>(op: Record<string, unknown> | Record<string, unknown>[], reason: string, shown?: string[], recheck?: (plan: object) => Promise<void>): Promise<R> {
  needPasskeys();
  const env: CommandEnvelope = { v: 1, mode: 'plan', ops: Array.isArray(op) ? op : [op], idempotency_key: newKey(), reason };
  const p = await postJson<{ plan_id: string; preview?: { op?: string; id?: string }[]; step_up: RequestOptionsReply }>('/owner/begin', env);
  if (shown) {
    // one row per item; an op on several items also has a summary row first (op `bulk`, no id)
    const planned = (p.preview ?? []).filter((r) => r.op !== 'bulk').map((r) => r.id);
    if (planned.length !== shown.length || !shown.every((id) => planned.includes(id))) throw new PlanDiffers();
  }
  await recheck?.(p);
  const out = await getAssertion(p.step_up);
  return await confirmed(
    postJson<R>('/owner/finish', {
      plan_id: p.plan_id,
      idempotency_key: newKey(),
      assertion: { challenge_id: p.step_up.challenge_id, ...out },
    }),
  );
}

/**
 * One passkey check for a list of asset confirms (FT-2012), each naming the
 * version shown. The server leaves out those that changed since and names
 * them: `left` is told before the passkey is asked for.
 */
export async function confirmAssets(assets: { id: string; version: string }[], reason: string, left: (ids: string[]) => void): Promise<void> {
  needPasskeys();
  const ops = assets.map((a) => ({ op: 'confirm', id: a.id, expected_version: a.version }));
  const env: CommandEnvelope = { v: 1, mode: 'plan', ops, idempotency_key: newKey(), reason };
  const p = await postJson<{ plan_id: string; dropped?: string[]; step_up: RequestOptionsReply }>('/owner/begin', env);
  left(p.dropped ?? []);
  const out = await getAssertion(p.step_up);
  await confirmed(
    postJson<unknown>('/owner/finish', {
      plan_id: p.plan_id,
      idempotency_key: newKey(),
      assertion: { challenge_id: p.step_up.challenge_id, ...out },
    }),
  );
}

export function securityPage(signal?: AbortSignal): Promise<SecurityPage> {
  return getJson<SecurityPage>(`${A}/security`, signal);
}

/** Add another passkey to this account: a fresh check first, then the new one. */
export async function addPasskey(label: string): Promise<void> {
  await reauth();
  const opts = await postJson<CreationOptionsReply>(`${A}/passkeys/add/begin`);
  const out = await createAttestation(opts);
  await postJson(`${A}/passkeys/add/finish`, { challenge_id: opts.challenge_id, label, ...out });
}

export async function revokePasskey(id: string): Promise<void> {
  await reauth();
  await postJson(`${A}/passkeys/revoke`, { id });
}

export async function revokeToken(id: string): Promise<void> {
  await reauth();
  await postJson(`${A}/tokens/revoke`, { id });
}

/**
 * The Chrome extension's sign-in (F-064.5), step one: the server checks the
 * request (a registered extension, its own redirect, known scopes) and
 * answers with the passkey options and what would be granted.
 */
export function extAuthorizeBegin(p: ExtAuthorizeParams): Promise<ExtAuthorizeReply> {
  return postJson<ExtAuthorizeReply>(`${A}/ext/authorize/begin`, p);
}

/**
 * Step two: one passkey tap for exactly that request. Returns the address to
 * send the browser to (the extension's own, with a one-time code).
 */
export async function extAuthorizeFinish(p: ExtAuthorizeParams, opts: ExtAuthorizeReply): Promise<string> {
  needPasskeys();
  const out = await getAssertion(opts);
  const r = await postJson<{ redirect: string }>(`${A}/ext/authorize/finish`, {
    ...p,
    challenge_id: opts.challenge_id,
    ...out,
  });
  return r.redirect;
}

/** End one extension token. No fresh check: it only takes access away. */
export async function revokeExtToken(id: string): Promise<void> {
  await postJson(`${A}/ext-tokens/revoke`, { id });
}

export async function revokeAllExtTokens(): Promise<number> {
  const r = await postJson<{ revoked?: number }>(`${A}/ext-tokens/revoke-all`);
  return r.revoked ?? 0;
}

export async function revokeSession(id: string): Promise<void> {
  await postJson(`${A}/sessions/revoke`, { id });
}

export async function signOut(): Promise<void> {
  await postJson(`${A}/signout`);
  dropHeldDraft();
}

export async function signOutEverywhere(): Promise<number> {
  const r = await postJson<{ ended?: number }>(`${A}/signout-everywhere`);
  dropHeldDraft();
  return r.ended ?? 0;
}

/** Plain words for what went wrong. Never shows a code or a stack. */
export function sayError(e: unknown): string {
  if (e instanceof DOMException) {
    if (e.name === 'NotAllowedError' || e.name === 'AbortError') {
      return 'Cancelled, or the passkey check timed out. Nothing changed.';
    }
    if (e.name === 'NotSupportedError') {
      return 'This browser cannot use passkeys here. Open FlynnOS in Safari or Chrome at its own https address.';
    }
    if (e.name === 'InvalidStateError') {
      return 'This device already has a passkey for FlynnOS. Nothing changed.';
    }
    if (e.name === 'SecurityError') {
      return 'This page cannot use passkeys here. Open FlynnOS at its own address, over https.';
    }
    return 'This device could not do the passkey step.';
  }
  if (e instanceof ApiFailure) {
    switch (e.code) {
      case 'rate_limited':
        return 'Too many tries. Wait a minute and try again.';
      case 'bad_link':
        return 'This link does not work: it may be used, expired or mistyped. Ask for a new one.';
      case 'already_enrolled':
        return 'A passkey already exists. To add a device or recover, ask for a recovery link.';
      case 'too_many_passkeys':
        return 'There are as many passkeys as allowed. Remove one first.';
      case 'duplicate_credential':
        return 'That passkey is already enrolled.';
      case 'reauth_required':
        return 'A fresh passkey check is needed first. Try again.';
      case 'last_passkey':
        return 'This is the last passkey. Add another before removing it, or you would be locked out.';
      case 'not_found':
        return 'That is already gone.';
      case 'bad_label':
        return 'That name is not allowed. Use plain letters, numbers and spaces.';
      case 'failed':
        return e.status === 401
          ? 'That passkey was not accepted. Try again.'
          : 'The new passkey was not accepted. Try again.';
      case 'unauthorized_client':
        return 'This extension is not registered with FlynnOS. Nothing was shared.';
      case 'invalid_scope':
      case 'invalid_request':
        return 'The extension asked for something FlynnOS does not allow. Nothing was shared.';
      case 'sign_in_not_configured':
      case 'auth_unavailable':
        return 'Sign-in is not set up on the server yet.';
      default:
        return `The server said no (${e.status}). Nothing changed.`;
    }
  }
  return 'Cannot reach the server. Nothing changed.';
}
