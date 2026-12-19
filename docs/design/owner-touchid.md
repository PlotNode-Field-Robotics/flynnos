# FLYNN KEY: one Touch ID per PORTAL session unlocks owner powers (design)

Status: **design only, waiting for Flynn's yes** (F-044 #3). Nothing here is built.
Issue: K-6, **#70** (epic #60). Sea: FT-74. Decisions it builds on: F-015 #6,
F-025, F-026, F-031, F-032 #2, F-043 (CDX-002), F-044 #3.
It replaces the interim verifier in `docs/design/owner-local-root.md`.

## 1. In one paragraph

PORTAL keeps writing as Flynn the `human` over MCP, exactly as today
(`docs/portal-live.md`). When Flynn wants an owner power, PORTAL opens a
**second, non-MCP SSH link** (the *owner link*), ARCADE sends a fresh
challenge, the Mac signs it with a **Secure Enclave key that needs Touch ID**,
and ARCADE checks the signature against the **public key it holds from
enrollment**. If it checks out, ARCADE opens a short-lived **owner session**
that lives only on that owner link, inside the ledger service. Owner ops go
down that link, each one also signed by a throwaway session key that lives only
in PORTAL's memory. MCP never carries a proof, a token or an owner op, so no
agent can become the owner through MCP, and no Claude write can show as
`flynn`.

## 2. Threat model

What we protect: the owner-only acts (section 6). Writes Flynn already makes as
`human` are out of scope here (F-032 #1).

Trusted: the Secure Enclave and Touch ID on Flynn's Mac; root on ARCADE (see
the honest limit below); the `flynnosd` service binary.

| Attacker | Can | Cannot |
|---|---|---|
| **Compromised or confused agent (Claude, a subagent, Grok) on MCP**, local or remote (`mcp.plotnode.io`, F-030) | Everything an agent may do today. Claim to be `human` if it already runs code as the service user (known limit in `portal-live.md`). Ask Flynn to unlock. | Become the owner: `Tron::owner` refuses `Channel::Mcp`; MCP has no tool, argument or header that carries a proof or a session; the owner link is not MCP and is not reachable from the HTTP server or the hub. Produce a signature: it never holds the Secure Enclave key. Ride Flynn's owner session: the session is bound to one owner-link connection and to a key held in PORTAL's memory. |
| **Stolen SSH key** (PORTAL's MCP key or the owner-link key copied off the Mac) | Write as `human` (MCP key). Open the owner link and receive a challenge (owner-link key). | Sign the challenge: that needs the Secure Enclave on Flynn's Mac **and** his finger. Both SSH keys are `restrict` + forced command, so no shell, no port forwards. |
| **Malware on the Mac running as Flynn's user** | Use the SSH keys; ask the Secure Enclave to sign (a Secure Enclave key blob works for any process of the same user on that Mac); show a fake Touch ID reason text. So it can **trick** Flynn into one press. While an owner session is open, try to reach into PORTAL. | Sign anything **without a finger on the sensor**: every signature with the FLYNN KEY needs a fresh Touch ID (no reuse window, no password fallback). Copy the private key off the Mac (it never leaves the Secure Enclave). Reach into PORTAL's memory while it runs with the hardened runtime and no `get-task-allow` (needs root, or turning off SIP). Act after the session ends (idle 15 min, hard max 4 h, screen lock, sleep, quit). |
| **Malware with root on the Mac** | Anything Flynn can do while his finger is used, including injecting into PORTAL during an open session. | Pull the private key out of the Secure Enclave, or sign without a Touch ID press. |
| **Anyone with root on ARCADE, including Claude's `claude` account (full sudo, F-031)** | Enroll its own key, patch the binary, edit files. Root on ARCADE is trusted by every part of FlynnOS today. | Do it unseen: every enrollment, unlock and owner op is in DISC (read through TRAIL), the sudo log and I/O TOWER, and a new key shows a banner in PORTAL that only Flynn's Touch ID clears (section 5). |

**Honest limit (conflict to name, F-031):** Touch ID stops MCP, agents and
non-root accounts. It does not stop root on ARCADE. Claude has full sudo there
by decision, so Claude *could* enroll a key. This design turns that from silent
into loud (banner, 24 h wait for any key added after the first, audit), but it
does not make it impossible. Making it impossible means taking full sudo away
from `claude` on ARCADE, which would change F-031. That is Question 5.

**ARCADE has no landlock and no Yama**, so any process can trace another
process of the same uid. Therefore:

- the owner session table, the challenge nonces and the enrolled keys live only
  inside the `flynnosd` service, never in the per-connection relay process;
- `flynnosd` and the owner relay call `prctl(PR_SET_DUMPABLE, 0)` at start,
  which blocks same-uid `ptrace` and `/proc/<pid>/mem` without Yama;
- the relay holds no secret: it only passes bytes between SSH stdio and the
  service socket. Owning the relay gives nothing that a stolen SSH key does not.

## 3. The mechanism

### 3.1 Keys

| Key | Where | Made by | Used for |
|---|---|---|---|
| **FLYNN KEY** (P-256) | Secure Enclave on Flynn's Mac. Access control `privateKeyUsage` + `biometryCurrentSet`. No password fallback. | PORTAL setup (section 5) | Signing one unlock challenge per session |
| FLYNN KEY public key | ARCADE, `<data>/auth/owner-keys.toml` (root-owned, 0644; the locked auth folder of F-030 #4, outside the ledger and exports), plus its fingerprint in DISC | `sudo flynnosd owner enroll` | Checking unlock signatures |
| **Session key** (P-256, throwaway) | PORTAL's memory only; made fresh at each unlock, wiped on lock | PORTAL | Signing each owner op in that session |
| Owner-link SSH key | `~/.ssh/flynnos-owner` on the Mac, forced command on ARCADE | Flynn, once | Transport only; proves nothing about the owner |

`biometryCurrentSet` means adding or removing a fingerprint on the Mac kills the
key; Flynn then enrolls a new one (section 5). That is deliberate: a new finger
added by someone else cannot sign.

**The signer.** Apple's Secure Enclave signing is only reachable cleanly from
CryptoKit, which is Swift. Two ways, same seam (`OwnerSigner`, section 9):

- **(a) recommended:** a tiny Swift helper `flynn-key` (about 100 lines: `create`,
  `pubkey`, `sign`) shipped inside PORTAL's app bundle, called by PORTAL over
  stdin/stdout, as #70 already sketches ("a small signer the CLI calls"). It
  stores the key's encrypted blob (`dataRepresentation`, useless off this
  Mac's Secure Enclave) in PORTAL's support folder. No Apple developer account
  is needed.
- (b) pure Rust through `security-framework` / `objc2-local-authentication`. A
  persistent Secure Enclave key there needs the data-protection keychain, which
  needs a signed app with a keychain entitlement (a paid Apple developer ID).

Rust stays the rule everywhere else; (a) is the only non-Rust file. That is a
rules question (Question 1).

### 3.2 The owner link

A second SSH key with its own forced command, separate from PORTAL's MCP key:

```
restrict,command="/usr/local/bin/flynnosd owner link --session mac-app" ssh-ed25519 AAAA... portal-owner
```

`flynnosd owner link` is the relay. It connects to a new service socket
`<data>/disc.seg.mcp/owner-link.sock` (0600, service user, in the 0700 run
directory; never on the network; not the MCP socket and not the root-only
`owner.sock`). The relay speaks a small length-prefixed CBOR protocol, **not
MCP**: `hello`, `challenge`, `unlock`, `op`, `lock`, `status`. No MCP server,
hub, HTTP route or remote connector can reach this socket, and `flynnos-mcp`
never opens it (a test asserts that its binary has no client for it).

Owner ops enter TRON through a new channel, `Channel::Owner` (added to the table
in `principal.rs`; role `Agent` until `Tron::owner` accepts a proof).
`Tron::owner` accepts `Cli`, `Web` and `Owner` and keeps refusing `Mcp`.

### 3.3 Unlock (one Touch ID)

1. Flynn clicks an owner action (or "Unlock owner"). PORTAL opens the owner
   link and makes a fresh session key.
2. ARCADE sends a challenge. Canonical CBOR, every field required:

   ```
   purpose   "flynnos-owner-unlock/1"
   host      ARCADE's host id (from its SSH host key fingerprint)
   key_id    the enrolled FLYNN KEY id
   nonce     32 random bytes, single use, kept only in the service
   session   "portal-owner:<16 random bytes>" (made by ARCADE)
   portal    "mac-app" (the forced command's --session)
   issued    time, expires = issued + 60 s
   code      4 letters, shown in PORTAL and in the Touch ID prompt
   ```
3. PORTAL appends the session key's public key, shows the code, and asks
   `flynn-key sign`. macOS shows the Touch ID sheet: "Unlock FlynnOS owner
   powers on ARCADE (code K7QF)".
4. Flynn presses. The Secure Enclave signs `SHA-256(challenge ‖ session_pub)`.
5. ARCADE checks, in order, and refuses on the first miss:
   - the link is an owner link (`Channel::Owner`), never MCP;
   - the nonce is outstanding, unused, under 60 s old; it is burnt now either way;
   - `purpose`, `host`, `portal` and `session` match what it sent;
   - `key_id` is enrolled, active and not revoked, and not in its 24 h wait;
   - the ECDSA P-256 signature checks with that public key (`p256` crate, low-S
     enforced);
   - fewer than 3 failed unlocks in the last 10 minutes.
6. The `FlynnKey` `OwnerVerifier` returns true, `Tron::owner` gives
   `Principal { agent: "flynn", session: "portal-owner:...", role: Owner,
   channel: Owner }`, and the service records the owner session:
   `{ session, key_id, session_pub, link_conn_id, opened, last_op, seq = 0 }`.

There is no bearer token. The "owner session token" is that server-side record:
it is only usable from the one owner-link connection that opened it, and only
with ops signed by the session key it names.

### 3.4 Each owner op

PORTAL sends `op { seq, batch }`, signed by the session key over
`(session, seq, SHA-256(batch))`. ARCADE checks: the session is open and bound
to this connection; `seq` is exactly last + 1; the signature checks with
`session_pub`; the batch only uses owner-session ops (section 6). Then it plans
and applies through TRON as usual (`plan`/`apply`, F-016 #7), and the service
stays the ledger's only writer. Plans are shown in PORTAL before apply, as for
every other write.

### 3.5 Who a write is by

Owner writes are stamped agent `flynn`, role `owner`, channel `owner`, session
`portal-owner:...` and shown as "Flynn (owner, Touch ID)". `human` writes stay
"Flynn (via Mac app)". Local-root owner writes stay agent `owner`, session
`cli:local-root:...`. The name `flynn` with role owner can only come from this
path; Claude's and every agent's writes keep their own names (F-032 #1, F-037 #6).

## 4. Session length, idle, and ending it

| Rule | Value (recommended) |
|---|---|
| Idle timeout (no owner op) | 15 minutes |
| Hard limit from unlock | 4 hours |
| One owner session at a time | A new unlock ends the old one (PORTAL shows "ended: unlocked elsewhere") |
| Ends at once when | Flynn presses Lock; PORTAL quits; the owner link drops; the Mac's screen locks or it sleeps (PORTAL listens for the system notifications and sends `lock`, then drops the link); the key is revoked |
| After ending | PORTAL wipes the session key; ARCADE deletes the record; the next owner action asks Touch ID again |

Revocation, all root on ARCADE (and each one an audit entry):

- `sudo flynnosd owner sessions`: list open owner sessions.
- `sudo flynnosd owner lock-all`: end every owner session now.
- `sudo flynnosd owner revoke <key-id>`: revoke a key (ends its sessions; the
  service reloads `owner-keys.toml` at once over `owner.sock`).

## 5. Enrollment (once per Mac key)

Flynn never types a secret into Claude, and nothing secret leaves the Mac: only
a public key and a signature.

1. **On the Mac:** PORTAL, Settings, "Set up FLYNN KEY". `flynn-key create`
   makes the key; PORTAL signs a proof-of-possession challenge with it (one
   Touch ID) and sends `{ pubkey, pop_signature, label "Flynn's MacBook" }`
   down the owner link as an `enroll-request`. ARCADE stores it as **pending**
   (inert: a pending key cannot unlock). PORTAL shows the key's fingerprint as
   six words.
2. **On ARCADE:** Flynn runs `sudo flynnosd owner enroll` (PORTAL's built-in
   terminal logs in as him). It talks to the root-only `owner.sock`
   (`SO_PEERCRED` uid 0, the existing local-root proof), shows the pending
   key's six words, and asks `enroll? [y/N]`. Flynn checks the words match
   PORTAL and types `y`.
3. The key becomes active (**first key: at once**). It is written to
   `owner-keys.toml` and its fingerprint, label and enrolling actor go into
   DISC.

**Any key after the first** (a second Mac, a replaced Mac, a new fingerprint):
either confirmed in PORTAL with a Touch ID from a key that is already active
(active at once), or, if no active key is left, it waits **24 hours** with a red
PORTAL banner "A new owner key was added at <time>. Not you? Revoke." This is
how a root account that is not Flynn (section 2) gets caught before its key
works.

When the key works, the `LocalRoot` verifier is turned off for owner *ops*
(`flynnosd owner apply|add-category` keep their shape but ask for a Touch ID
on the Mac, or refuse with a pointer to PORTAL). `owner.sock` stays, for
`enroll`, `revoke`, `sessions` and `lock-all` only.

## 6. What it unlocks

Exactly the acts that today need `Role::Owner`; nothing new is added:

| Power | Rule / decision |
|---|---|
| Set, change, unset or move a question's `answer` | F-025 (planner check) |
| Mark an unanswered question answered, close it done, or change its kind | F-026, `TK-015` |
| Release another's claim without its token (owner beats claims) | F-015 #2, F-032 #2 |
| Pin or unpin a Codex article | F-043, `CDX-002` |
| Create a top-level category / area | F-012 #3, F-025 #3, `TK-010` |
| Archive, unarchive, void or restore a top-level category / area | `TK-014` |
| Owner rights (cancel beats claims, needs no version; comment always works) as rights-gate warnings, not refusals | F-015 #1, #2, #4; `clu::Gate::Rights` |
| Undo someone else's write | `undo.rs` (owner may undo any actor's batch) |

Not unlocked by Touch ID: enrolling or revoking owner keys (root on ARCADE),
remote-MCP grants (the consent-page PIN, F-030 #2), anything in App Safety.

## 7. Audit (DISC, read through TRAIL)

Each event is a DISC record (the service is its only writer) with a TRAIL
upcaster and a projection `owner_sessions`; the audit query (K-5, #69) can
answer "who used owner powers, when, from which key":

| Kind | Fields |
|---|---|
| `owner.enroll_requested` | key fingerprint, label |
| `owner.enrolled` | key id, fingerprint, label, by (local-root actor), active-from |
| `owner.unlock` | session, key id, portal, ok / refused + reason (bad sig, replay, expired, revoked, waiting, rate-limited) |
| `owner.lock` | session, reason (manual, idle, max, sleep, screen-lock, quit, link-drop, superseded, revoked, lock-all) |
| `owner.revoked` | key id, by |
| owner batches | the normal batch record, actor `flynn` / owner / channel `owner` / session |

3 refused unlocks in 10 minutes block unlocks for 15 minutes and show a PORTAL
alert.

## 8. UI (PORTAL)

- **Lock indicator** in the status line, always visible: `OWNER locked` (grey)
  or `OWNER 14:58` (amber, idle minutes left), plus an amber hairline round the
  window while unlocked.
- **Owner-only controls** (answer, close unanswered, release another's claim,
  pin, top-level category actions) are shown, not hidden. While locked they
  carry a small key mark; using one starts the unlock and then does that action,
  so one press of the button plus one Touch ID does the job.
- **The Touch ID sheet** is the macOS system sheet raised by `flynn-key`, with
  the reason text and the 4-letter code; PORTAL shows the same code beside the
  action, so Flynn can see the press is for this.
- **Lock now** button and a menu item; a key chosen at build from the GEM key
  list (a new `ui-action` GEM page in group `Global`, F-042 #5).
- **Banners:** "Owner session ended (idle)"; the red new-key banner (section 5);
  the failed-unlock alert.
- The `is_owner()` already used by the tickets view (`portal-live`
  `tickets_backend.rs`) returns true only while the owner session is open.

## 9. Testing seam (free GitHub Actions, no Touch ID on runners)

The one thing a runner cannot do is press a finger. Everything else is tested.

- **`OwnerSigner` trait in PORTAL** (`pubkey()`, `sign(bytes)`):
  `EnclaveSigner` (calls `flynn-key`; macOS only) and `SoftSigner` (a
  software P-256 key), the latter only behind the `soft-owner-key` cargo
  feature, enabled for tests and the UI tour, never in a release build. A CI
  check fails if a release build's feature set includes it (same pattern as
  `test-owner-uid`).
- **Server side is pure Rust** (`FlynnKey` verifier, challenge encoding,
  session table with an injected clock), tested on the Linux runner: good
  signature; wrong key; tampered field; replayed nonce; expired challenge;
  wrong host or portal; revoked key; key in its 24 h wait; idle and hard
  timeouts; `seq` gaps and replays; op not on the owner list; an op on a
  different connection; MCP channel always refused (`Tron::owner` with
  `Channel::Mcp`); rate limit. Property tests on the challenge encoding
  (decode is canonical; any changed byte fails). A small Kani harness on the
  "MCP is never owner" check joins K-4 (#65).
- **End to end on Linux:** real `flynnosd` + `flynnosd owner link` + a test
  client with `SoftSigner`, enrolled through the existing `test-owner-uid`
  hook.
- **macOS runner:** builds `flynn-key` and PORTAL; the UI tour
  (`portal-ui-tour.yml`) adds frames for locked, unlocking, unlocked and
  ended, using `SoftSigner`.
- **Fixtures:** one real signature captured once on Flynn's Mac (public data)
  is kept as a test vector, so the DER format from the Secure Enclave is pinned.
- **Real Touch ID** is checked once by hand, from a short runbook
  (`docs/runbooks/owner-touchid.md`, written with the build): set up, unlock,
  idle-out, sleep-lock, revoke.

## 10. Rollout

1. Flynn's yes on this design and the questions below (F-044 #3).
2. Server: `Channel::Owner`, `FlynnKey` verifier, owner-link socket and relay,
   session table, audit kinds, `enroll`/`revoke`/`sessions`/`lock-all`, all
   tested on Linux. LocalRoot stays on.
3. Mac: `flynn-key` helper, `OwnerSigner`, PORTAL lock indicator and unlock
   flow, UI tour frames. GEM pages for the new CLI commands and UI action.
4. Install on ARCADE; Flynn adds the owner-link SSH key line (Claude opens the
   exact file and prints the line) and does enrollment (section 5).
5. Runbook check on the real Mac.
6. Turn LocalRoot off for owner ops; update `owner-local-root.md`,
   `portal-live.md`, `kernel.md` §2.2 and decisions; close #70.

## Questions for Flynn

1. **May the Touch ID part be a tiny Swift helper inside PORTAL?** Apple only
   lets Swift talk to the fingerprint chip cleanly; everything else stays Rust.
   The pure-Rust way needs a paid Apple developer account. *Claude: yes.*
2. **Should an unlock last until 15 minutes of no owner actions, and never more
   than 4 hours?** After that, one more finger press. *Claude: yes.*
3. **Should the Mac password NOT work instead of Touch ID?** If your finger
   doesn't work, you'd use `sudo flynnosd owner ...` on ARCADE instead.
   *Claude: yes, no password.*
4. **Should any new owner key after the first wait 24 hours, with a red banner,
   unless you okay it with your existing Touch ID?** This catches a key you
   didn't add. *Claude: yes.*
5. **Is it OK that someone with root on ARCADE (including Claude's admin
   account, F-031) could still add a key, as long as you always see it
   (banner, audit)?** Saying no means taking full sudo away from Claude on
   ARCADE, which changes F-031. *Claude: yes for now; revisit with App Safety.*
