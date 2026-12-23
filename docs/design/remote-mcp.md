# Remote MCP with OAuth: threat model and design (v3)

Status: **approved to build** (owner, 2026-12-06), with the owner's answers to
the v1 questions (§12) and the security review of v2 folded in. Builds design
A from the research in `docs/research/remote-mcp/oauth-free.md` (#151, FT-13)
on the host `mcp.plotnode.io`. The Cloudflare side (DNS, tunnel, rules) is the
owner's; this work only builds and tests code on localhost. Nothing here
exposes anything to the internet.

**Built (on main, localhost only):**
- `flynnos-auth` (#159): scopes, client allowlist, tokens, PKCE, PIN hash, grant store, the OAuth state machine, rate limiter.
- `flynnosd grants ...` and the `[remote]` config; `export` leaves `auth/` out (#160, #162).
- The remote router in `flynnos-mcp` (#164): metadata, `/authorize` and consent page, `/token`, `/revoke`, bearer to grant identity, audit, rate limits.
- The background check that compares pinned client metadata with the published documents (`client-metadata.yml`, §4).
- The Claude app's restricted SSH key and the `--human` / reserved `flynn` identity rules (F-031 #3, #201).

**Not built:**
- Area scopes enforced in the MCP core (§10 step 7, #170, deferred until a client needs limited write).
- The scoped profile (FT-138, F-061.2): `[remote] profile = "scoped"` limits the door to the reads, `comment`, and `apply` with capture ops only; the rest answers `not_on_this_door` and points at SSH. Default `full` (today's behaviour) because live remote sessions plan, apply and claim; the owner flips it with `flynnos apply` (needs a restart). See `docs/gem/settings/flynnosd.remote.md`.
- I/O TOWER events for local grant changes (#161): the audit today is the grant store and the sudo log.
- Turning it on: the PIN, the Cloudflare tunnel and rules, and adding the connector (§13 is the owner's checklist). The one-year cap (F-030 #7, `grant_max_days = 365`, §11) is built and takes effect only once a grant exists.

Inputs: F-007 (agent identity is self-asserted until per-agent auth), F-015 §6
(owner proof is never self-asserted; MCP never stamps owner level) and §8
(audit under everything), F-017 (one TOML config), F-023 (few tools), F-029
(FlynnOS on ARCADE, reached over SSH for now). Specs: MCP authorization
2026-07-28, RFC 9728 (protected resource metadata), RFC 8414 (AS metadata),
RFC 7636 (PKCE), RFC 8707 (resource indicators), RFC 7009 (revocation),
RFC 9207 (`iss` in the authorization response), RFC 8252 (loopback redirects),
OAuth 2.1 and the OAuth security BCP (RFC 9700), Client ID Metadata Documents
(CIMD).

Words: **RS** = the resource server (`/mcp`). **AS** = the authorization server
(`/authorize`, `/token`, `/revoke`). Both are one process on one hostname.
**Client** = an app that connects (Claude, Claude Code, later Grok), named by
its `client_id`. **Grant** = one owner approval of one client, with a label
(the same client may hold several, e.g. one per Claude account); it owns one
live refresh token and its access tokens. **Owner** = the human with USER
RIGHTS (F-015 §1).

---

## 1. Goal and non-goals

Goal: Claude on the web, the phone and Cowork reaches FlynnOS on ARCADE through
`https://mcp.plotnode.io/mcp` as a named remote agent, with the access level
the owner picked for that client, approved once and revocable at once.

Non-goals:
- Owner level over MCP. A remote token is always an **Agent** principal. No
  scope grants owner-only actions; no remote path stamps owner level or USER
  RIGHTS (F-015 §6 stays true).
- A LAN listener. F-007's stage-2 rule still applies to any LAN bind.
- Changing stdio. `flynnos-mcp` over stdio (and over SSH, F-029) is unchanged,
  except that the `remote-` agent-name prefix becomes reserved (§6.2).
- App Safety (runtime safety of the robot); that is `docs/app-safety/`, later.

## 2. Shape

```
Claude (Anthropic cloud) ──HTTPS──▶ Cloudflare edge ──tunnel──▶ cloudflared (ARCADE)
                                    (2nd layer)                      │ http://127.0.0.1:PORT
                                                                     ▼
 GRID (flynnosd) [remote] ┌───────────────────────────────────────────────────────────┐
                          │ /.well-known/oauth-protected-resource[/mcp]   (RFC 9728)   │
                          │ /.well-known/oauth-authorization-server       (RFC 8414)   │
 flynnos_mcp::remote      │ /authorize  /authorize/confirm  /token  /revoke            │
 (router)                 │ /mcp  ← bearer → grant → identity {agent, session, scopes} │
                          └──────────────┬──────────────────────────┬──────────────────┘
                                         │ MCP core → TRON           │ auth/.lock (flock)
                                         ▼                           ▼
                                       ledger            /var/lib/flynnos/auth/ (0700)
                                                                     ▲
              (as GRID's user) flynnosd grants set-pin | unlock | list | revoke | pending | approve
```

- **GRID serves it.** The remote endpoints are a router in the library
  (`flynnos_mcp::remote`) that GRID (`flynnosd`, which owns the kernel) serves
  when the config has a `[remote]` section. It shares GRID's kernel, I/O TOWER
  bus and RECOGNIZER, like the hub socket does.
- **The Claude app's key (F-031 #3).** The Claude app's MCP connection uses its
  own key on the owner's account, and that key's `authorized_keys` line is
  `restrict` plus a forced `command="/usr/local/bin/flynnos-mcp ..."`: no
  shell, no forwarding, no pty. Anything beyond stdio MCP needs Claude's
  separate `claude` account (sudo, audited).
- **Users on ARCADE.** `auth/` is 0700 and its files 0600, owned by the user
  GRID runs as. Claude has its own account `claude` on ARCADE with full sudo
  (owner's decision, 2026-12-06); the Claude app's MCP transport uses a
  dedicated key on the owner's account restricted to
  `command="/usr/local/bin/flynnos-mcp ..."` (no shell). So the PIN protects
  against outsiders, not against Claude (§3, accepted risk). The code takes
  the data dir and user from config, so GRID can later move to a dedicated
  service user `flynnos` owning `/var/lib/flynnos` without code changes; that
  is designed for but not required now.
- **Identity comes only from the token** (§6.2). The handler ignores the
  `x-flynnos-agent` / `x-flynnos-session` headers on this router (a mismatch
  is audited). There is no static bearer token in this mode.
- **Loopback bind only.** `[remote].listen` must be a loopback address; GRID
  refuses anything else. TLS is the tunnel's job.
- **Host and Origin checks stay on:** the allowed host is the host of
  `public_url` (DNS-rebinding guard); `Origin` is checked on the browser POSTs.
- Config (F-017):

  ```toml
  [remote]
  enabled = true
  listen = "127.0.0.1:8790"            # loopback only
  public_url = "https://mcp.plotnode.io"
  grant_max_days = 365                 # absolute lifetime of a grant (§6)

  [[remote.client]]                    # one entry per client app
  client_id = "https://claude.ai/…"    # the exact CIMD URL (pinned, §4)
  name = "Claude"
  agent = "claude"                     # grants write as remote-claude[.label]
  redirect_uris = ["https://claude.ai/api/mcp/auth_callback"]
  scopes = ["flynnos:read", "flynnos:write"]    # the most it can ever get
  preselect = ["flynnos:read", "flynnos:write"] # ticked on the consent page
  enabled = true

  [[remote.client]]
  client_id = "…"                      # Claude Code's CIMD URL
  name = "Claude Code"
  agent = "claude-code"
  redirect_uris = ["http://localhost/callback", "http://127.0.0.1/callback"]  # any port
  scopes = ["flynnos:read", "flynnos:write"]
  preselect = ["flynnos:read"]
  enabled = false                      # built and tested, shipped off
  ```

  Adding Grok later is one more `[[remote.client]]` entry with, say,
  `scopes = ["flynnos:read"]`.

## 3. Threat model

Assets: the ledger (items, history, claims), the ability to write as an agent,
the owner PIN, and the grant store.

Who can reach what:

| Actor | Reaches | Can do without a grant | Must never get |
|---|---|---|---|
| Anyone on the internet | metadata, `/authorize`, `/token`, `/revoke`, `/mcp` (via the tunnel) | read public metadata; open a consent page (rate limited); get 401s | a code, a token, any ledger data |
| Any other Claude user | the same, through Anthropic's cloud, with Claude's real `client_id` | reach the consent page | a grant (needs the owner PIN) |
| A client acting for the owner (Claude and all its subagents) | `/mcp` with its grant | what the grant's effective scopes allow, as its own `remote-` agent | more scopes; another grant's session; a stdio agent's claims or undo; owner level |
| A holder of a leaked access token | `/mcp` until expiry or revocation | what the grant allows, for at most 1 h | a refresh, other grants, owner level |
| A holder of a leaked refresh token | `/token` | rotate it; the real client's next refresh then trips reuse detection (§6) | a silent, lasting second copy |
| The Claude app's restricted SSH key on the owner's account | `flynnos-mcp` over stdio only (forced command, no shell) | everything stdio gives, as its self-asserted agent | a shell; a `remote-` agent name |
| Claude's own `claude` account on ARCADE (full sudo) | everything, as root | everything | **accepted risk**: Claude-as-root is trusted (below) |
| Any other shell as root or as GRID's user | everything | — | out of scope: that is the whole machine |
| Cloudflare | TLS plaintext at the edge | see traffic in transit, including tokens and a PIN typed on the consent page | tokens at rest (only hashes are stored) |

**Key restriction (F-031 #3).** The Claude app's SSH key on the owner's
account is limited in `authorized_keys` to `restrict` and a forced command
that runs `flynnos-mcp` and nothing else, so a leaked copy of that key gives
stdio MCP as that key's agent, never a shell. The forced command also
fixes the writer's identity.

**Accepted risk: Claude with root on ARCADE** (owner's decision, 2026-12-06).
Claude's `claude` account has full sudo, so a shell-level Claude can read the
PIN hash, edit the grant store, approve a consent request locally or run
anything as GRID's user. The PIN and the consent gate protect against
outsiders, not against Claude. What covers Claude here is audit, not
prevention: every grant change is an I/O TOWER event, every root action is in
the sudo log, and `flynnosd grants list` shows every live grant. A later
dedicated service user (§2) narrows only what Claude can do without sudo.

Threats and answers:

1. **Unauthorised grant.** Claude's `client_id` is the same for every Claude
   user, so anyone can add our URL as a connector and reach the consent page.
   Answer: **every** `/authorize` needs the owner PIN, even for a client that
   already has a grant. "Approved once per client" means a grant that is then
   used silently by everything behind that connector, not a consent page that
   skips the PIN.
2. **Consent phishing (residual risk).** An attacker adds our URL to *their*
   Claude account and gets the owner to type the PIN on the real consent page
   (for example by sending the link with a pretext). The PIN cannot tell the
   owner's Claude account from the attacker's: both arrive as the same client.
   This risk remains until passkeys bind approval to the owner's device, and is
   reduced by:
   - the page's warning, in bold above the PIN field: "Approve only if you
     just clicked Connect in Claude yourself. If someone sent you this link,
     close it.";
   - the page shows the request's display id and creation time (home zone),
     the client's name and the redirect host;
   - an immediate pinned I/O TOWER alert on every `grant.approved`, with the
     grant id, label, client, scopes and the exact revoke command;
   - Cloudflare Access (email code) in front of `/authorize*` is
     **recommended**: it puts a second, owner-only factor in front of the page.
3. **PIN guessing.** Answer: 5 wrong PINs in total (across all requests) lock
   the PIN; a locked PIN is refused **before** any Argon2 work, and only
   `flynnosd grants unlock` on ARCADE unlocks it (no timed unlock). Each try is
   counted under the store lock **before** its Argon2 check starts, so parallel
   tries cannot exceed the count, and only one Argon2 check runs at a time
   (others get 429). Each consent request also dies after 5 tries. Per source
   address (`CF-Connecting-IP`), more than 10 consent pages an hour or 3 wrong
   PINs blocks that address from `/authorize*` until `grants unlock`. A lock
   blocks only new approvals; live grants keep working.
4. **PIN phishing on a look-alike site.** Answer: the owner types the PIN only
   on `mcp.plotnode.io`; Cloudflare Access in front of the page and the
   lockout limit what a phisher can do with it; passkeys remove it later.
5. **Offline cracking of the PIN hash.** Answer: Argon2id (memory-hard), the
   file is 0600 in a 0700 dir, excluded from exports and backups, and the PIN is
   at least 8 characters; `set-pin` warns about digits-only PINs under 10
   characters. Because Cloudflare sees the PIN in transit, rotate it with
   `set-pin` from time to time, and passkeys move up the list.
6. **Code or token theft in transit.** PKCE S256 is mandatory (`plain` is
   refused); authorization codes live 60 s, are single use, and a reused code
   revokes everything issued from it. Redirect URIs match the allowlist
   exactly; for loopback clients only the port may differ (RFC 8252 §7.3). The
   authorization response carries `iss` (RFC 9207), exactly the issuer string
   in the metadata.
7. **Token replay at another server / confused deputy.** Every code and token
   is bound to `resource = <public_url>/mcp` (RFC 8707); `/token` and `/mcp`
   check it exactly. The server never forwards a client's token (no
   pass-through).
8. **Stolen refresh token.** Rotation on every use; reuse beyond the grace
   (§6) kills the grant. Idle limit 30 days, absolute limit
   `grant_max_days`.
9. **Session hijack.** The server runs stateless (MCP 2026-07-28 has no
   sessions; rmcp's legacy session mode is off), so there is no
   `Mcp-Session-Id` to steal: every request is authenticated by its own
   token, and a revoked or replaced grant's next request gets 401. If
   session mode ever comes back, sessions must be bound to their grant.
10. **Scope escalation.** A token's effective scopes are its grant's scopes
    **intersected with the client's current config**: narrowing a client in
    config narrows its live grants within seconds (GRID re-reads the
    config file every 5 s; a bad edit is logged and the running allowlist
    stays; a changed `public_url` needs a restart); a disabled or removed client's
    grants are refused on every `/mcp` and `/token` request. Tools the
    effective scopes do not cover are left out of `tools/list` and refused in
    the MCP core per request (§6.1).
11. **Identity collision.** Undo, claims and plan binding are keyed by agent
    name. Remote grants write as `remote-<agent>[.<label>]`, a prefix that the
    stdio `--agent` flag, the `x-flynnos-agent` header and the hub hello
    refuse, so no self-asserted local client can act as a remote grant or the
    reverse.
12. **CSRF and clickjacking on the consent page.** The consent request is
    bound to a `__Host-` cookie (Secure, HttpOnly, SameSite=Strict); POSTs
    need a matching `Origin`; `frame-ancestors 'none'`, `X-Frame-Options:
    DENY`, `Referrer-Policy: same-origin`, `Cache-Control: no-store`, a CSP
    with no scripts and **no `form-action`** (it would block the redirect back
    to the client in some browsers); the PIN field has `autocomplete="off"`.
    Every value echoed on the page (client name, client id, display id) is
    HTML-escaped.
13. **SSRF through CIMD.** The server never fetches client metadata documents:
    clients are pinned in config (§4).
14. **Grant store disclosure.** Tokens and codes are stored only as SHA-256
    hashes (256-bit tokens), the PIN only as Argon2id; `auth/` is mode 0700,
    files 0600, and both `flynnosd export` and backups leave
    it out.
15. **Logs leaking secrets.** Nothing logs a token, code, PIN, cookie, the
    `Authorization` header or a `/token` or `/authorize/confirm` body; logs
    carry the grant id and an 8-hex prefix of a token's hash. A test sends
    known secrets through every endpoint and checks no log line contains them.
16. **Resource exhaustion.** `/mcp` bodies are capped (1 MiB) before parsing;
    JSON-RPC batch arrays are refused; Argon2 is single-flight; the store file
    stays small because expired items are pruned on every write.

**Cloudflare is a second layer.** Every check above is in the server. If the
tunnel's WAF, IP and Access rules were all removed, the server must still be
safe; the conformance tests run with no Cloudflare at all. (Threat 2 is the
one place where Cloudflare Access adds real protection, hence "recommended".)

## 4. Clients: CIMD allowlist, DCR off

- No `registration_endpoint`; DCR is off. Unknown or disabled `client_id` → an
  error page (never a redirect to an unverified URI; the echoed id is
  escaped), audited with the `client_id` so the owner can add it.
- One `[[remote.client]]` entry per client (§2): exact `client_id`, display
  name, agent name, exact `redirect_uris`, maximum `scopes`, `preselect`,
  `enabled`. The config is checked at start: unknown scopes, `preselect`
  outside `scopes`, a non-https redirect (other than loopback), a redirect with
  a query or fragment, an agent name that would not fit, or duplicate ids
  refuse to start.
- **Claude (hosted)**: on. Redirect `https://claude.ai/api/mcp/auth_callback`.
  Preselects full agent (read + write).
- **Claude Code (localhost)**: `client_id` is
  `https://claude.ai/oauth/claude-code-client-metadata` (pinned in
  `ci/remote-clients.json`). Built and tested in CI, shipped `enabled =
  false`. Redirects `http://localhost:{port}/callback` and
  `http://127.0.0.1:{port}/callback`, any port. Preselects read-only.
- Any other client (Grok later): preselects read-only.
- **Pinned, checked out of band:** the server makes no outbound request. A
  background CI job (never blocking) fetches each pinned public client's
  metadata document and compares its `redirect_uris` and auth method with the
  pin; a difference opens an issue.
- Public clients only: `token_endpoint_auth_methods_supported = ["none"]`;
  PKCE is the proof.

## 5. The consent gate (owner PIN)

### 5.1 The PIN

`flynnosd grants set-pin` (run as GRID's user) asks for a PIN twice without echo
and stores an Argon2id hash (m=19 MiB, t=2, p=1, in a PHC-style string) in
`auth/pin`. Claude never sees or stores it. Changing the PIN does not touch
live grants; setting it also clears a lock. Without a PIN, the consent page
refuses every request (the local path in §5.3 still works).

### 5.2 Flow

1. The client opens `GET /authorize?response_type=code&client_id=…&redirect_uri=…
   &code_challenge=…&code_challenge_method=S256&resource=<public_url>/mcp
   &scope=…&state=…`.
2. The server checks: client allowlisted and enabled; redirect URI allowed;
   S256; `resource` exact; requested scopes known (unknown → `invalid_scope`).
   A bad client or redirect → error page. Anything else bad → error redirect
   with `state` and `iss`.
3. It records a **consent request** (random id, display id like `K7Q-4MD`,
   creation time, source address, client, redirect, PKCE challenge, `state`,
   expiry 5 min, tries 0), sets the cookie, and shows the page: the warning
   (threat 2), display id and creation time, the client's name and redirect
   host, a checkbox per scope the client may get (preselected as configured;
   the client's requested scopes are shown, not obeyed), each with plain words
   for what it allows and `devices:shell` marked dangerous, a **label** field
   (default `main`; a second Claude account gets its own label), the PIN
   field, Approve and Deny.
4. `POST /authorize/confirm`: cookie, `Origin`, request live, source not
   blocked, PIN not locked, chosen scopes ⊆ client maximum, label valid; then
   the try is counted and saved; then (single flight) Argon2id verify; then,
   under the store lock again, the outcome is saved. On success: the PIN
   failure count resets, an auth code is issued (60 s, single use) and the
   browser gets `302` to `redirect_uri?code=…&state=…&iss=<issuer>`.
5. The client calls `/token` (§6). The grant is made at the code exchange.
   A grant with the same client and label is replaced (its tokens die);
   other labels stay. From then on everything behind that connector (Claude
   and all its subagents, on every surface) uses the grant; refresh renews it
   silently until it is revoked, idle for 30 days, or `grant_max_days` old.

Deny, expiry or 5 wrong PINs on one request → `error=access_denied` redirect,
audited.

### 5.3 Local alternative

For a locked or unset PIN: `flynnosd grants pending` lists open consent
requests with display id, creation time, source address, client and requested
scopes; `flynnosd grants approve <display id> [--scopes …] [--label …]`
approves the one whose display id the owner reads on his page. The code is
still issued only when the page is submitted (Continue), so it goes to the
browser that opened the request, through the same redirect.

### 5.4 Passkey (sooner rather than later)

The consent page asks for a WebAuthn assertion from the owner's passkey (Face
ID / Touch ID), matching F-015 §6, and can then replace the PIN. It binds
approval to the owner's device, which closes threat 2 and keeps the PIN out of
Cloudflare's view. Verifying ES256 needs a pure-Rust P-256 crate; that
dependency is its own decision.

## 6. Tokens, scopes, identity and the grant store

- **Format:** opaque, 32 random bytes from the OS, base64url, with prefixes
  `fos_at_` (access), `fos_rt_` (refresh), `fos_ac_` (auth code) and `fos_ck_`
  (consent cookie), so secret scanning can spot them. No JWTs: opaque tokens
  make revocation instant and need no signing keys.
- **Stored hashed:** SHA-256 (`disc-sha256`, std only). Lookup is by hash.
- **Access token:** 1 hour. **Refresh token:** 30 days from its issue (the
  idle limit), rotated on every use; the grant's **absolute** limit is
  `grant_max_days` (default 365) from its approval, after which the owner
  approves again.
- **Rotation and reuse:** a refresh returns a new pair and retires the old
  refresh token. Reusing the **immediately previous** refresh token is allowed
  **up to 3 times within 30 seconds** of the rotation (a client retrying after
  a lost response); each such reuse rechecks everything a normal refresh does
  (grant live, client enabled, resource, scope), issues a fresh pair and
  revokes the pair issued before it, so only one pair is ever live. Any other
  reuse (an older token, a 4th reuse, after 30 s, or a clock that went back)
  revokes the whole grant and returns `invalid_grant` (audited, pinned). Dead,
  expired or revoked → `invalid_grant`, which tells the client to reconnect.
- **`/token`:** `application/x-www-form-urlencoded` only; grants
  `authorization_code` (with `code_verifier`, `redirect_uri`, `client_id`,
  `resource`) and `refresh_token` (with `client_id`, optional `resource` that
  must match, optional `scope` that may only narrow the access token). JSON
  answers with `Cache-Control: no-store`. Errors per RFC 6749 §5.2.
- **Grant:** `{id, client_id, label, agent, scopes, resource, created,
  last_used, approved_by: "pin" | "local", refresh: {hash, prev_hash,
  rotated_at, grace_used, expires, retired}, access: [{hash, expires,
  scopes}], revoked}`.

### 6.1 Scopes

A registry of scopes, each mapped to the tool calls it allows (the per-tool
scope idea from IsoKron):

| Scope | Allows |
|---|---|
| `flynnos:read` | every read tool: `brief`, `find`, `get`, `history`, `plan` |
| `flynnos:write` | every write tool (`write: true` in `tools.rs`): `apply`, `claim`, `release`, `comment`; needs `flynnos:read` |
| `<area>:read`, `<area>:write` (e.g. `tickets:write`, `logs:read`) | the same tools, limited to one area (an item kind or an `@` view) |

- "Full agent" = `flynnos:read` + `flynnos:write`. It is still an Agent: owner
  actions (owner cancel, answering Flynn-only fields, F-025/F-026, anything
  needing USER RIGHTS) are not in any scope and cannot be granted.
- **Effective scopes** = the token's scopes ∩ the client's current `scopes`
  in config, computed on every request.
- **Where they are checked:** in the MCP core, per request. The identity the
  router puts on each request carries the effective scopes; the core's
  `writer()` gate (where `read_only` is checked today) refuses a write the
  scopes do not allow, and every write path goes through it (a test calls
  every write tool with a read-only identity). `tools/list` leaves out tools
  the scopes do not cover, so Claude never sees a tool it cannot use and
  never loops on step-up authorization. The kernel is not involved.
- HTTP `403 insufficient_scope` is used only when a token's effective scopes
  are empty (for example its client was narrowed to nothing).
- **Area scopes** are in the registry and config syntax from the start, but
  enforcing them needs the core to check the area of every item a call reads
  or writes. Until that PR lands, the config check refuses area scopes in a
  client's `scopes`, so nothing can be granted that is not enforced.

### 6.2 Identity

- Agent: `remote-<client agent>` for the label `main`, else
  `remote-<client agent>.<label>` (at most 48 characters; labels are 1 to 16
  of `a-z0-9-`). The prefix `remote-` is reserved: `--agent`, the
  `x-flynnos-agent` header and the hub hello refuse it.
- Session: `<grant id>`; every write in the ledger records
  it, so "who changed what" names the grant.
- Subagents of the same Claude share the grant's agent name, as the owner
  asked. LIGHTCYCLE records their calls at grant level; calls are told
  apart only when the client sends a turn key (`x-flynnos-turn` or the
  `_meta` key), so there is no per-chat separation otherwise.

### 6.3 The grant store

`/var/lib/flynnos/auth/` (that is, `<data dir>/auth/`; dir 0700, files 0600,
owned by GRID's user):
- `.lock`: a stable lock file, never replaced. Every change takes an
  exclusive `flock` on it, **reads `grants.json` from disk**, changes it,
  writes it atomically (temp file, fsync, rename, fsync dir) and releases the
  lock. Nothing writes back a copy it read earlier, so a revoke from the shell
  is never lost to a server write.
- `grants.json`: grants, consent requests, auth codes, the PIN failure count
  and lock, blocked source addresses, and a `generation` counter bumped on
  every write.
- `pin`: the Argon2id hash.

The server keeps a read cache for the token check on `/mcp` and re-reads the
file whenever its `generation` differs from the cached one (read under a
shared lock on every request; the file is small). `last_used` is written only
at refresh, so `/mcp` traffic never writes the store.

Not in the ledger, because tokens rotate every hour per client (a
tamper-evident record per refresh, forever, for data with no history value),
token hashes are secrets-adjacent while the ledger is exported and read by
agents, and the kernel should stay out of auth. Grant lifecycle events go to
I/O TOWER (§7).

`flynnosd export` leaves `auth/` out, and the backup notes say to leave it
out; an imported data dir starts with no grants and no PIN.

### 6.4 Revocation

- Local: `flynnosd grants list` (id, client, label, agent, scopes, created,
  last used, idle and absolute expiry), `grants revoke <id>`,
  `grants revoke --all`.
- RFC 7009 `POST /revoke` (form-urlencoded, `token`, optional
  `token_type_hint`, `client_id`): revoking a refresh token revokes the grant;
  revoking an access token revokes that token. Always `200` for unknown tokens.
- A revoked grant's next `/mcp` request gets 401.

## 7. RS behaviour on `/mcp` and audit

- Body capped at 1 MiB before parsing; a JSON-RPC batch (a top-level array)
  is refused with 400.
- No or bad `Authorization` → `401` with
  `WWW-Authenticate: Bearer resource_metadata="<issuer>/.well-known/oauth-protected-resource/mcp", scope="flynnos:read"`;
  expired or revoked adds `error="invalid_token"`.
- No sessions: each request stands on its own token (threat 9).
- Metadata (RFC 9728) at `/.well-known/oauth-protected-resource/mcp` and the
  root form: `resource`, `authorization_servers: [<issuer>]`,
  `scopes_supported`, `bearer_methods_supported: ["header"]`.
- AS metadata (RFC 8414) at `/.well-known/oauth-authorization-server`: `issuer`,
  the three endpoints, `response_types_supported: ["code"]`,
  `grant_types_supported: ["authorization_code", "refresh_token"]`,
  `code_challenge_methods_supported: ["S256"]`,
  `token_endpoint_auth_methods_supported: ["none"]`,
  `revocation_endpoint_auth_methods_supported: ["none"]`, `scopes_supported`,
  `client_id_metadata_document_supported: true`,
  `authorization_response_iss_parameter_supported: true`. No
  `registration_endpoint`.

Audit: every event goes to GRID's I/O TOWER with
grant id, client, label, agent, token-hash prefix, source address and outcome;
never secrets. Grants, wrong PINs, locks and reuse are source `flynnos.auth`;
its warnings and errors are also written to the service's own log (the
`flynnos` journal namespace), so they outlive a restart (FT-1511). What anyone
can cause (refusals, limits, consent pages) is source `flynnos.auth.requests`,
at most 60 lines a minute per source address, so a flood cannot crowd out the
first. Events: `authorize.start`, `authorize.rejected`,
`consent.created`, `consent.expired`, `consent.denied`, `pin.wrong` (warn),
`pin.locked` (error, pinned, once per lock), `pin.still_locked` (warn),
`source.blocked` (warn), `grant.approved`
(error-level alert, pinned until acked, with the revoke command),
`grant.replaced`, `token.issued`, `token.refreshed`, `refresh.grace`,
`refresh.reuse` (error, pinned), `grant.revoked` (warn), `rs.unauthorized`,
`rs.rate_limited`, `identity.header_ignored`. Tool calls are already recorded
by LIGHTCYCLE with the agent and session, which now come from the grant.

## 8. Rate limits (server side)

Token buckets in memory, on the monotonic clock:
- `/mcp`: per grant 120 requests/min, burst 30.
- `/token` and `/revoke`: **failures only**, per source address, 20/min; a
  valid request is never throttled.
- `/mcp` with a bad or expired token: always `401` with `WWW-Authenticate`, so
  the client refreshes; over 30/min per source address only the logging stops.
- `/authorize`: at most 64 open consent requests, 2 per source address (a third
  replaces that address's oldest). When all 64 are open, a new one replaces the
  oldest of the busiest network (an IPv6 /48 counts as one), never one approved
  with `grants approve`, so strangers cannot use up the slots. Per source
  address 10 new an hour (then blocked until `grants unlock`, threat 3); refused
  requests 30/min per source address, then `429`.
- PIN: the global count and lock and the per-request tries (threat 3); one
  Argon2 check at a time.
- Over a limit → `429` with `Retry-After`, audited.

The source address is `CF-Connecting-IP` when it parses and the peer is
loopback (cloudflared on ARCADE), else the peer address. It is used for these
limits and for logs, never to grant anything.

## 9. Cloudflare (owner's side, second layer)

Suggested: a named tunnel to `[remote].listen`; **Cloudflare Access (email
code) in front of `/authorize*`, recommended** (threat 2); `/mcp`, `/token`,
`/revoke` only from Anthropic's published egress range (see the research doc;
check before use; the Claude Code loopback client needs its own rule if turned
on); WAF managed rules; one rate-limit rule. A short checklist comes with the
last PR.

## 10. Code plan

Small PRs, each green before the next. **Status:** steps 1 to 6 are built (#159, #160, #164 and the client-metadata job); step 7 is not (#170).

1. `flynnos-auth` crate: scopes registry, client config and redirect matching,
   tokens and hashing, PKCE, PIN hashing (Argon2id), the grant store
   (`.lock`, read-modify-write, generation), the OAuth state machine
   (consent, PIN tries and lock, source blocks, code, refresh with grace and
   lifetimes, revoke, access check with effective scopes, labels), rate
   limiter. Unit tests with an injected clock and RNG.
2. `flynnosd grants set-pin | unlock | list | revoke | pending | approve`;
   `export` leaves `auth/` out; `[remote]` config parsing and checks.
3. MCP core: identity carries scopes; `writer()` checks them on every write
   path; `tools/list` filtered; `remote-` prefix reserved for stdio, header
   and hub.
4. `flynnos_mcp::remote`: metadata, 401, `/authorize` and consent page,
   `/authorize/confirm`, `/token`, `/revoke`; bearer → identity; body cap and
   batch refusal; session binding; rate limits; audit.
5. GRID serves the router when `[remote]` is set; conformance tests in CI on
   localhost only: the whole flow with a fake hosted client and a fake Claude
   Code loopback client, wrong PKCE/resource/redirect, unknown or disabled
   client, narrowed client, code reuse, refresh reuse inside and past the
   grace, idle and absolute expiry, revoked tokens, read-only grant on every
   write tool, session bound to another grant, PIN lock and shell unlock,
   source block, header identity ignored, `remote-` names refused locally,
   metadata shape, no secrets in logs. stdio tests unchanged.
6. Background job: compare pinned client metadata with the published
   documents (§4).
7. Area scopes enforced in the MCP core; the config check then allows them.

Dependency: `argon2` (RustCrypto, MIT/Apache, pure Rust; brings `blake2`,
`password-hash`, `phc`, `base64ct`, `cmov`, `ctutils`) for the PIN, in
`flynnos-auth` only. Everything else is in the tree: axum, tokio and rmcp in
`flynnos-mcp`, SHA-256 from `disc-sha256`, `toml` in `flynnosd`. Form parsing
is a few lines by hand; HTML is static templates with escaping.

Owner's part, later: set the PIN, tunnel and rules (Access on
`/authorize*`), add the connector; a dedicated service user when wanted.

## 11. Decided after v3

- **Absolute grant lifetime:** `grant_max_days = 365` (owner, 2026-12-06): at
  most one PIN entry per client per year. It stays configurable; 0 means no
  absolute limit.
- Claude keeps full sudo on ARCADE through its own `claude` account; the
  Claude app's MCP key on the owner's account is restricted to `flynnos-mcp`
  (no shell); Claude-as-root is an accepted, audited risk (§3).

## 12. Owner answers (2026-12-06)

- **Q1** Approval is once per client app; everything behind that connector
  shares the grant and refreshes silently until revoked. Consent needs an owner
  PIN set once with `flynnosd grants set-pin` (Argon2id; Claude never knows
  it), typed on the consent page, with attempt limits and lockout. The
  per-request shell approval stays as an optional local alternative.
- **Q2** Grants live on ARCADE under `/var/lib/flynnos/auth/` (0700 dir, 0600
  files, service user only), outside the ledger, excluded from exports.
- **Q3** No global default: the consent page picks the access level per client,
  preselecting full agent (read + write, never owner) for Claude and read-only
  for others. Scopes are per client, with narrower area scopes for later
  clients such as Grok.
- **Q4** Refresh reuse: up to 3 reuses within 30 s, then reuse revokes the grant.
- **Q5** Claude Code's localhost OAuth is built and tested in CI, shipped
  disabled in config.

Notes: Claude's `client_id` is shared by all Claude users, so the PIN is asked
on every consent page, including a re-connect (threat 1). The owner has two
Claude accounts, so one client may hold several grants, told apart by label
(§5.2).

## 13. Turning it on (owner checklist)

On ARCADE, as the service's user:
1. Add `[remote]` and the client entries to `flynnosd.toml` (template in the
   config file's comments); keep `listen` on loopback.
2. `flynnosd grants set-pin` (8+ characters; letters or 10+ digits).
3. Restart the service; the log says `remote mcp up`.

On Cloudflare (the owner's account):
4. A named tunnel from ARCADE to `[remote].listen`, hostname
   `mcp.plotnode.io`.
5. Cloudflare Access (email code) on `/authorize*` (recommended, threat 2).
6. Optional: `/mcp`, `/token`, `/revoke` only from Anthropic's published
   egress range; one rate-limit rule; WAF managed rules.

In Claude:
7. Add the custom connector `https://mcp.plotnode.io/mcp` and press Connect.
   The hosted Claude `client_id` is not published yet: the first try is
   refused and I/O TOWER shows `authorize.rejected` with the `client_id`
   Claude sent. Check it is an `https://claude.ai/...` URL, put it in the
   `[[remote.client]]` entry (and in `ci/remote-clients.json`), restart,
   and press Connect again: check the request id and time, tick the
   access, type the PIN.
8. Check `flynnosd grants list` on ARCADE and the pinned `grant.approved`
   alert in I/O TOWER.

Backups: leave `<data dir>/auth/` out of every backup and copy; `flynnosd
export` already does. Revoke with `flynnosd grants revoke <id>` (or
`--all`); a locked PIN opens with `flynnosd grants unlock`.
