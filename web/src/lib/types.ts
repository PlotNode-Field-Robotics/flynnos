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

// ---- /api/v1/auth (crates/flynnos-portal-api, auth_routes.rs) ----
// Every byte string in these bodies is base64url, no padding. Times are
// milliseconds since 1970 (UTC).

/** A WebAuthn credential descriptor as the server sends it (JSON form). */
export interface CredentialDescriptorJSON {
  type: 'public-key';
  id: string;
}

/** POST signin/begin and reauth/begin. */
export interface RequestOptionsReply {
  challenge_id: string;
  publicKey: {
    challenge: string;
    rpId: string;
    timeout: number;
    userVerification: UserVerificationRequirement;
    /** Empty or absent: a discoverable credential is used. */
    allowCredentials?: CredentialDescriptorJSON[];
  };
}

/** POST enrol/begin and passkeys/add/begin. */
export interface CreationOptionsReply {
  challenge_id: string;
  publicKey: {
    rp: { id: string; name: string };
    user: { id: string; name: string; displayName: string };
    challenge: string;
    pubKeyCredParams: { type: 'public-key'; alg: number }[];
    timeout: number;
    attestation: AttestationConveyancePreference;
    authenticatorSelection: {
      residentKey: ResidentKeyRequirement;
      requireResidentKey: boolean;
      userVerification: UserVerificationRequirement;
    };
    excludeCredentials?: CredentialDescriptorJSON[];
  };
}

export interface PasskeyRow {
  id: string;
  label: string;
  alg: string;
  created: number;
  last_used: number | null;
  backup_eligible: boolean;
}

export interface SessionRow {
  id: string;
  passkey_label: string;
  created: number;
  last_seen: number;
  source: string;
  /** This is the session asking. */
  current: boolean;
}

/** An agent grant; the page calls it a token. */
export interface TokenRow {
  id: string;
  agent: string;
  client_id: string;
  label: string;
  scopes: string[];
  created: number;
  last_used: number;
  approved_by: string;
}

/** GET /api/v1/auth/security (200 when signed in, 401 when not). */
export interface SecurityPage {
  passkeys: PasskeyRow[];
  sessions: SessionRow[];
  tokens: TokenRow[];
}

/** One allowlisted Home Assistant entity inside a tile. */
export interface TileEntity {
  id: string;
  label: string;
  /** `ok`: fresh value; `stale`: last value, link not alive; `unavailable`/`unknown`: no value. */
  status: 'ok' | 'stale' | 'unavailable' | 'unknown';
  /** Home Assistant's state text; null unless `ok` or `stale`. */
  state: string | null;
  unit: string | null;
  /** When Home Assistant last changed it (ms since the epoch), if known. */
  changed_ms: number | null;
}

export interface TileRow {
  id: string;
  label: string;
  /** `fresh`: link alive and a value; `stale`: grey, shows its age; `unknown`: no value. */
  state: 'fresh' | 'stale' | 'unknown';
  /** Seconds since Home Assistant was last heard, when stale. */
  age_s: number | null;
  entities: TileEntity[];
}

/** GET /api/v1/tiles (signed in). Values are outside data from Home Assistant. */
export interface TilesResponse {
  configured: boolean;
  source: 'home_assistant';
  provenance: 'outside';
  link: 'off' | 'connecting' | 'up' | 'stale' | 'down';
  now_ms: number;
  heard_ms: number | null;
  tiles: TileRow[];
}
