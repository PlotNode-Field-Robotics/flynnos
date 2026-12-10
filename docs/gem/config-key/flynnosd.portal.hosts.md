---
id: flynnosd.portal.hosts
kind: config-key
summary: flynnosd config key `portal.hosts`
spec_hash: f1aeff6cd3f023b4
---

# flynnosd.portal.hosts

`[portal] hosts` lists the public host names the Portal listener answers to. A request whose `Host` header is not on the list, or is not `localhost`, `127.0.0.1` or `[::1]`, is refused with 421 before anything else happens. That is the guard against a web page on another site reaching the listener through your own browser (DNS rebinding). Names only: no port, scheme or path; up to 8; default empty (loopback names only). **The first name is the sign-in host**: the passkey relying party is that name, and the Portal's page origin is `https://<that name>`. With the list empty, no one can sign in (every gated route stays 401) and `owner portal-enrol-link` says so.

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
```

Caddy must pass the browser's `Host` through unchanged, which `reverse_proxy` does by default: do not add `header_up Host`. `X-Forwarded-Host` is never read.

The same guard makes any request that can change something (not GET, HEAD or OPTIONS) come from a page on an allowed host: `Sec-Fetch-Site` must be `same-origin` and `Origin`, when sent, must be exactly `https://<an allowed name>` (no other port) or `http://<a loopback name>:<the listen port>`. Otherwise it is refused with 403.

## Sign-in: the `/api/v1/auth` routes

A person signs in with a passkey (Face ID or Touch ID). The server asks the browser for attestation `none` and user verification `required`, and takes ES256 and EdDSA keys only. Passkeys are made as discoverable keys (`residentKey: required`). The session is the `__Host-session` cookie (`Secure; HttpOnly; SameSite=Strict; Path=/`, no `Domain`), a random value of which only a hash is stored; it ends after 30 days without use and is renewed while you use it, and (a suggestion, for you to confirm or change) no session lives past 90 days whatever its use: you sign in again. Every sign-in makes a new cookie and drops the old one.

Open to anyone, each try rate limited by the real client address (the TCP peer, plus the last entry of Caddy's `X-Forwarded-For` when the peer is the proxy on this box) and checked, never trusted:

- `POST /api/v1/auth/signin/begin`, `signin/finish`: a passkey sign-in; `finish` sets the cookie. As a suggestion, `begin` sends an empty `allowCredentials` list (the browser offers the passkeys it holds for this site), so the open endpoint names no credential id and does not say whether anyone is enrolled.
- `POST /api/v1/auth/enrol/begin`, `enrol/finish`: send the one-time link from `sudo flynnosd owner portal-enrol-link` in the body. The first passkey, or a recovery.

Needs a session:

- `POST reauth/begin`, `reauth/finish`: a fresh passkey check. It lives two minutes, belongs to that session and is used up by one add or revoke.
- `POST passkeys/add/begin`, `passkeys/add/finish`: add another passkey (needs a fresh check).
- `POST passkeys/revoke`, `tokens/revoke` with `{"id": ...}`: remove a passkey (never the last one) or revoke an agent token. Each needs a fresh check; a stolen cookie alone cannot do either.
- `POST sessions/revoke` with `{"id": ...}`, `POST signout`, `POST signout-everywhere`: end one session, this one, or all. A cookie is enough. Ending the session you are on (by its listed id, as well as by `signout`) also tells the browser to drop the cookie.
- `GET passkeys`, `sessions`, `tokens`, `security`: the lists. They hold no secret: only short ids, labels and times.

Bodies are JSON (`Content-Type: application/json`, at most 16 KiB); byte values are base64url. A refused passkey check is always the same plain `{"error":"failed"}`; the reason goes to the service log (`portal auth` lines), not to the caller. Wrong or missing sign-in is 401, a missing fresh check is 403 `reauth_required`, a rate limit is 429 with `Retry-After`.

Why: the daemon's door is on loopback, and the only name it should answer to is the Portal's own.
