// Sign-in: the passkey stays on the Portal. The extension opens the Portal's
// authorize page with launchWebAuthFlow, gets a one-time code back in the
// redirect, and trades it (PKCE) for a short-lived scoped token.
// The token lives only in chrome.storage.session (memory; gone when the
// browser closes; not readable by content scripts).

import { ALL_SCOPES, PortalError, type Scope, type Token } from "./api/types";

export const TOKEN_KEY = "flynnos.token";
/** Treat a token as expired this long before it really is. */
export const EXPIRY_SKEW_MS = 15_000;
/** A token claiming to live longer than a day is refused as malformed. */
export const MAX_TOKEN_LIFETIME_S = 86_400;

/** The slice of chrome.storage.StorageArea we use, so tests can fake it. */
export interface SessionStore {
  get(key: string): Promise<Record<string, unknown>>;
  set(items: Record<string, unknown>): Promise<void>;
  remove(key: string): Promise<void>;
}

export function chromeSessionStore(): SessionStore {
  return chrome.storage.session;
}

function isToken(v: unknown): v is Token {
  if (typeof v !== "object" || v === null) return false;
  const t = v as Partial<Token>;
  return (
    typeof t.value === "string" &&
    t.value.length > 0 &&
    typeof t.expiresAt === "number" &&
    Array.isArray(t.scopes)
  );
}

export async function loadToken(
  store: SessionStore,
  now: number = Date.now(),
): Promise<Token | null> {
  const got = await store.get(TOKEN_KEY);
  const t = got[TOKEN_KEY];
  if (!isToken(t)) return null;
  if (t.expiresAt - EXPIRY_SKEW_MS <= now) {
    await store.remove(TOKEN_KEY);
    return null;
  }
  return t;
}

export async function saveToken(store: SessionStore, token: Token): Promise<void> {
  await store.set({ [TOKEN_KEY]: token });
}

export async function clearToken(store: SessionStore): Promise<void> {
  await store.remove(TOKEN_KEY);
}

export function requireScope(token: Token, scope: Scope): void {
  if (!token.scopes.includes(scope)) {
    throw new PortalError("scope", `The token does not carry the "${scope}" scope.`);
  }
}

// ---- PKCE ----

function base64url(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function randomString(byteLen = 32): string {
  const buf = new Uint8Array(byteLen);
  crypto.getRandomValues(buf);
  return base64url(buf);
}

export async function pkceChallenge(verifier: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return base64url(new Uint8Array(digest));
}

export interface AuthorizeParams {
  origin: string;
  clientId: string;
  redirectUri: string;
  scopes: readonly Scope[];
  state: string;
  challenge: string;
}

export function buildAuthorizeUrl(p: AuthorizeParams): string {
  const u = new URL("/ext/authorize", p.origin);
  u.searchParams.set("client_id", p.clientId);
  u.searchParams.set("redirect_uri", p.redirectUri);
  u.searchParams.set("scope", p.scopes.join(" "));
  u.searchParams.set("state", p.state);
  u.searchParams.set("code_challenge", p.challenge);
  u.searchParams.set("code_challenge_method", "S256");
  return u.toString();
}

/** Pull the code out of the redirect, checking state. Throws on anything odd. */
export function parseRedirect(redirectUrl: string, redirectUri: string, state: string): string {
  const u = new URL(redirectUrl);
  if (`${u.origin}${u.pathname}` !== redirectUri.split(/[?#]/)[0]) {
    throw new PortalError("rejected", "Sign-in came back to an unexpected address.");
  }
  if (u.searchParams.get("state") !== state) {
    throw new PortalError("rejected", "Sign-in state did not match; try again.");
  }
  const err = u.searchParams.get("error");
  if (err) throw new PortalError("rejected", `The Portal refused sign-in (${err}).`);
  const code = u.searchParams.get("code");
  if (!code) throw new PortalError("rejected", "The Portal sent no sign-in code.");
  return code;
}

export interface ConnectDeps {
  store: SessionStore;
  clientId: string;
  redirectUri: string;
  /** chrome.identity.launchWebAuthFlow, narrowed. Resolves to the final URL. */
  launch: (url: string) => Promise<string | undefined>;
  fetchFn: typeof fetch;
  now?: () => number;
}

/** Run the passkey step on the Portal and store the resulting token. */
export async function connect(origin: string, deps: ConnectDeps): Promise<Token> {
  const verifier = randomString(48);
  const state = randomString(16);
  const url = buildAuthorizeUrl({
    origin,
    clientId: deps.clientId,
    redirectUri: deps.redirectUri,
    scopes: ALL_SCOPES,
    state,
    challenge: await pkceChallenge(verifier),
  });
  let finalUrl: string | undefined;
  try {
    finalUrl = await deps.launch(url);
  } catch (e) {
    throw new PortalError("not-connected", `Sign-in was closed or failed (${errText(e)}).`);
  }
  if (!finalUrl) throw new PortalError("not-connected", "Sign-in did not finish.");
  const code = parseRedirect(finalUrl, deps.redirectUri, state);

  let res: Response;
  try {
    res = await deps.fetchFn(new URL("/api/ext/v1/token", origin), {
      method: "POST",
      headers: { "content-type": "application/json" },
      credentials: "omit",
      redirect: "error",
      body: JSON.stringify({
        grant_type: "authorization_code",
        code,
        code_verifier: verifier,
        redirect_uri: deps.redirectUri,
        client_id: deps.clientId,
      }),
    });
  } catch (e) {
    throw new PortalError("network", `Could not reach the Portal (${errText(e)}).`);
  }
  if (!res.ok) throw new PortalError("rejected", `The Portal refused the token (HTTP ${res.status}).`);
  const body = (await res.json()) as {
    access_token?: unknown;
    expires_in?: unknown;
    scope?: unknown;
  };
  if (
    typeof body.access_token !== "string" ||
    typeof body.expires_in !== "number" ||
    !Number.isFinite(body.expires_in) ||
    body.expires_in <= 0 ||
    body.expires_in > MAX_TOKEN_LIFETIME_S ||
    typeof body.scope !== "string"
  ) {
    throw new PortalError("rejected", "The Portal sent a token reply we could not read.");
  }
  const granted = body.scope
    .split(/\s+/)
    .filter((s): s is Scope => (ALL_SCOPES as readonly string[]).includes(s));
  const token: Token = {
    value: body.access_token,
    expiresAt: (deps.now ?? Date.now)() + body.expires_in * 1000,
    scopes: granted,
  };
  await saveToken(deps.store, token);
  return token;
}

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
