import type { BuildResponse } from './types';

/** The build id compiled into this copy of the app. */
export const BUILD_ID: string = __BUILD_ID__;

/** Header every API request carries so the server can say this copy is old. */
export const BUILD_HEADER = 'X-Flynn-Build';

export class ApiFailure extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
  ) {
    super(`${status} ${code}`);
  }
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
  if (!res.ok) {
    let code = 'error';
    try {
      const body: unknown = await res.json();
      if (body && typeof body === 'object' && 'error' in body && typeof body.error === 'string') {
        code = body.error;
      }
    } catch {
      // not JSON: the status is all there is
    }
    throw new ApiFailure(res.status, code);
  }
  return (await res.json()) as T;
}

export function getBuild(signal?: AbortSignal): Promise<BuildResponse> {
  return getJson<BuildResponse>('/build', signal);
}
