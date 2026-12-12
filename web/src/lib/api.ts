import type { BuildResponse } from './types';

/** The build id compiled into this copy of the app. */
export const BUILD_ID: string = __BUILD_ID__;

/** Header every API request carries so the server can say this copy is old. */
export const BUILD_HEADER = 'X-Flynn-Build';

export class ApiFailure extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    /** The server's own plain sentence, when it sent one. */
    readonly detail: string = '',
    /** The message of each problem the server listed (a refused plan), plain text. */
    readonly problems: string[] = [],
  ) {
    super(`${status} ${code}`);
  }
}

/** A change was sent and no clear answer came back: it may or may not be done. */
export class Unconfirmed extends Error {}

/** Codes the server also uses when it cannot say whether the write is stored (crates/flynnos-items/src/store.rs). */
const NOT_KNOWN = new Set(['unavailable', 'internal_error']);

/**
 * Wait for the answer to a change already sent. A plain refusal (4xx) passes
 * through: nothing was written. Anything else (no answer, a server error, an
 * answer that cannot be read) becomes `Unconfirmed`.
 */
export async function confirmed<T>(sent: Promise<T>): Promise<T> {
  try {
    return await sent;
  } catch (e) {
    if (e instanceof ApiFailure && e.status >= 400 && e.status < 500 && !NOT_KNOWN.has(e.code)) throw e;
    throw new Unconfirmed();
  }
}

let onSignedOut: (() => void) | undefined;

/**
 * Called when the server says "sign in" on a route that needs a session
 * (401 with the error `sign_in_required`). Every screen but sign-in and enrol
 * needs a session, so the app has one place that sends the person to sign-in.
 * A 401 `failed` (a passkey check that did not pass) is not this.
 */
export function setSignedOutHandler(f: (() => void) | undefined) {
  onSignedOut = f;
}

/** What a refused answer says: its error code and plain words. */
export async function failure(res: Response): Promise<ApiFailure> {
  let code = 'error';
  let detail = '';
  const problems: string[] = [];
  try {
    const body: unknown = await res.json();
    if (body && typeof body === 'object' && 'error' in body && typeof body.error === 'string') {
      code = body.error;
    }
    if (body && typeof body === 'object' && 'message' in body && typeof body.message === 'string') {
      detail = body.message.slice(0, 400);
    }
    if (body && typeof body === 'object' && 'problems' in body && Array.isArray(body.problems)) {
      for (const p of body.problems.slice(0, 5) as unknown[]) {
        if (p && typeof p === 'object' && 'message' in p && typeof p.message === 'string' && p.message) problems.push(p.message.slice(0, 300));
      }
    }
  } catch {
    // not JSON: the status is all there is
  }
  if (res.status === 401 && code === 'sign_in_required') onSignedOut?.();
  return new ApiFailure(res.status, code, detail, problems);
}

/** A GET under /api/v1. Same origin only: the CSP's connect-src is 'self'. */
export async function getJson<T>(path: string, signal?: AbortSignal): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    method: 'GET',
    credentials: 'same-origin',
    cache: 'no-store',
    headers: { Accept: 'application/json', [BUILD_HEADER]: BUILD_ID },
    signal,
  });
  if (!res.ok) throw await failure(res);
  return (await res.json()) as T;
}

/**
 * A POST with a JSON body under /api/v1. The browser adds Origin and
 * Sec-Fetch-Site itself, which is what the server checks on every write.
 */
export async function postJson<T>(path: string, body: unknown = {}, signal?: AbortSignal): Promise<T> {
  const res = await fetch(`/api/v1${path}`, {
    method: 'POST',
    credentials: 'same-origin',
    cache: 'no-store',
    headers: {
      Accept: 'application/json',
      'Content-Type': 'application/json',
      [BUILD_HEADER]: BUILD_ID,
    },
    body: JSON.stringify(body),
    signal,
  });
  if (!res.ok) throw await failure(res);
  return (await res.json()) as T;
}

export function getBuild(signal?: AbortSignal): Promise<BuildResponse> {
  return getJson<BuildResponse>('/build', signal);
}
