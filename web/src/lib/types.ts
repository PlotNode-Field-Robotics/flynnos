// The API's types, written by hand to match crates/flynnos-portal-api for now.
// Generating them from an OpenAPI document (utoipa) is deferred until the API
// has more than a few routes; until then a contract test keeps these true.

export const API_VERSION = 1;

/** GET /api/v1/health */
export interface HealthResponse {
  ok: boolean;
  api: number;
}

/** GET /api/v1/build */
export interface BuildResponse {
  api: number;
  /** The daemon's own version string. */
  server: string;
  /** The web build id now in place on the server, if it knows one. */
  web: string | null;
  /** True or false when both ids are known; null when it cannot say. */
  client_stale: boolean | null;
}

/** An error body: { "error": "sign_in_required" } and the like. */
export interface ApiError {
  error: string;
  message?: string;
}

/** The command envelope of POST /api/v1/command (sign-in required). */
export interface CommandEnvelope {
  v: 1;
  mode: 'plan' | 'apply';
  ops?: Record<string, unknown>[];
  plan_id?: string;
  idempotency_key: string;
  reason?: string;
}

/** `changed` on /events: something changed, refetch what you show. */
export interface ChangedNotice {
  kind: string;
  id: string;
  seq: number;
}

/** `resync` on /events: you missed too much, refetch everything you show. */
export interface ResyncNotice {
  seq: number;
}
