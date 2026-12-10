# Portal API the extension needs

This is the contract the Portal must offer. The extension client is
`src/api/client.ts` (one module, interface in `src/api/types.ts`); tests use
`src/api/mock.ts`. Until the Portal serves these, the extension shows
"Portal not connected" and sends or shows nothing (RL-16: no fake data).

All paths are on the Portal origin set at build time. All bodies are JSON
unless noted. The extension sends `credentials: "omit"` (no cookies) and the
header `Authorization: Bearer <token>`. It follows no redirects on API calls.
Names are the extension's request; where Portal stage 8 (uploads) already has a
shape, stage 8 wins and `client.ts` changes to match.

## Scopes

| Scope | Allows |
|---|---|
| `capture` | pins and capture proposals (create only) |
| `codex-upload` | file upload into the Codex as outside data |
| `digest-read` | digest, tiles, orient card, brief text, PR ticket status |

A token carries only the scopes granted at sign-in. It can never confirm a
proposal, edit a ticket, or read chats. Error replies: `401` token missing or
expired (the extension shows "not connected" and offers Connect), `403` scope
missing, `413` file too large, anything else is shown as "refused".

## 1. Sign-in (F-064.5)

The passkey stays on the Portal. The extension never sees it.

1. Extension calls `chrome.identity.launchWebAuthFlow` with
   `GET /ext/authorize?client_id=<extension id>&redirect_uri=<chrome.identity.getRedirectURL()>&scope=capture codex-upload digest-read&state=<random>&code_challenge=<S256>&code_challenge_method=S256`
2. The Portal shows its passkey step (Face ID / Touch ID). On success it
   redirects to `redirect_uri?code=<one-time code>&state=<same state>`, or
   `redirect_uri?error=<reason>&state=...`. The code is single use and lives
   under a minute. The Portal must only redirect to `https://<extension id>.chromiumapp.org/...`
   for an extension id Flynn has registered.
3. `POST /api/ext/v1/token`
   ```json
   {"grant_type":"authorization_code","code":"...","code_verifier":"...","redirect_uri":"...","client_id":"..."}
   ```
   reply `200`:
   ```json
   {"access_token":"opaque","expires_in":900,"scope":"capture codex-upload digest-read"}
   ```
   No refresh token. Refresh means repeating step 1 (one passkey tap).
   Suggested lifetime: 15 minutes. The token is revocable on the Portal
   security page and the Portal checks revocation on every call.

The extension keeps the token only in `chrome.storage.session`.

**Portal side (built, FT-294).** `/ext/authorize` is a page of the Portal web
app. It sends the fields above to `POST /api/v1/auth/ext/authorize/begin`
(checked: an extension id listed in `[portal] extension_ids`, its own
`https://<id>.chromiumapp.org/` redirect, known scopes, S256), asks for one
passkey tap bound to exactly that request, and gets the redirect with the code
from `POST /api/v1/auth/ext/authorize/finish`. The token is `fos_xt_` plus 256
random bits, lives 15 minutes, is stored only as its SHA-256 in
`auth/ext.json`, and is listed and ended under Security. Token errors use the
OAuth codes (`invalid_grant`, `invalid_scope`, `unauthorized_client`,
`invalid_request`, `unsupported_grant_type`). On `/api/ext/v1/*` a request
with a Portal cookie, an `Origin` other than `chrome-extension://<registered
id>`, or any credential but this token is refused. The data behind sections
2 to 7 is not built yet: a valid call with the right scope gets `501
{"error":"not_built"}`.

## 2. Pin this chat (`capture`)

`POST /api/ext/v1/pins`
```json
{"url":"https://...","title":"...","site":"claude.ai","pinnedAt":"2000-01-01T00:00:00.000Z","link":"FT-12"}
```
`link` is a ticket or decision id or `null`. The Portal stores the URL and
title as outside data on that item (or as an unlinked pin) and fills the
"Resume" chat link. Reply `{"id":"..."}`.

## 3. Capture a selection as a proposal (`capture`)

`POST /api/ext/v1/captures`
```json
{"kind":"decision","status":"proposal","words":"exact selected text","wordsSha256":"<hex>","site":"claude.ai","model":null,"url":"https://...","title":"...","capturedAt":"2000-01-01T00:00:00.000Z"}
```
`kind` is `decision` or `review`. `words` is word for word. `model` is the
model name when the page shows it, else `null`. The Portal must store it as a
**proposal** (never a confirmed decision) attributed to the extension, keep
`words` verbatim, verify `wordsSha256`, and surface it for Flynn to confirm in
the Portal. Reply `{"id":"..."}`.

## 4. Upload into the Codex (`codex-upload`)

`POST /api/ext/v1/uploads`, `multipart/form-data` with two parts:
`meta` (JSON) and `file` (the bytes, with a filename).
```json
{"source":"page","url":"https://...","title":"...","capturedAt":"2000-01-01T00:00:00.000Z","outside":true}
```
`source` is `page`, `selection`, `pdf` or `file`. Shared with Portal stage 8:
it should call the same store-and-attach code and apply the same size and type
rules. The Portal stores everything as outside data whatever `outside` says.
Reply `{"blob":"sha256:<hex>","article":"CDX-12"}` (`article` may be `null`).

## 5. Digest (`digest-read`)

`GET /api/ext/v1/digest` reply:
```json
{"generatedAt":"2000-01-01T00:00:00.000Z",
 "needsFlynn":[{"id":"FT-1","title":"..."}],
 "dueSoon":[{"id":"FT-2","title":"..."}],
 "tiles":[{"id":"backup","label":"Backup","value":"ok","asOf":"2000-01-01T00:00:00.000Z"}]}
```
The same data the Portal home shows, with Flynn as the actor. Every tile
carries the instant of the real reading behind it (`asOf`); the side panel
shows its age. No placeholder values: omit a tile you have no reading for.

## 6. Orient card and brief text (`digest-read`)

`GET /api/ext/v1/orient-card` and `GET /api/ext/v1/brief-text`, each:
```json
{"text":"plain text to paste","generatedAt":"2000-01-01T00:00:00.000Z"}
```
The orient card is what gets inserted into a chat box. The brief text goes on
the clipboard for "Send brief to all four". Text only, no markup the sites
would need to interpret, and it must contain no secrets.

## 7. Sea ticket status for a GitHub PR (`digest-read`)

`GET /api/ext/v1/pr-status?repo=<owner/name>&pr=<number>` reply:
```json
{"tickets":[{"id":"FT-295","title":"...","status":"doing"}]}
```
Tickets whose PR comments or links name that pull request. Read-only. An
empty list is a valid answer.

## Notes for the Portal side

- CORS is not needed: the extension has the Portal origin in its manifest
  host permissions and sends from extension pages and the service worker.
- Rate limit per token; reject unknown `scope` values at sign-in.
- Log every call with the token id and the extension as the actor
  (RL-54: writes show under the writer's own name).
