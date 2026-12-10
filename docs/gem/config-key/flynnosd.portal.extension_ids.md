---
id: flynnosd.portal.extension_ids
kind: config-key
summary: flynnosd config key `portal.extension_ids`
spec_hash: e9545cb17bd4e319
---

# flynnosd.portal.extension_ids

`[portal] extension_ids` lists the FlynnOS Chrome extensions that may connect to the Portal (F-064.5). Each entry is a Chrome extension id: 32 letters from `a` to `p`, as `chrome://extensions` shows it once the extension is loaded. Up to 4; default empty, and with the list empty no extension can connect. An extension id is not a secret.

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
extension_ids = ["abcdefghijklmnopabcdefghijklmnop"]
```

How a listed extension connects:

1. Its **Connect** button opens the Portal page `/ext/authorize` in a small window. That page shows what the extension will be able to do and asks for **one passkey tap** (Face ID or Touch ID). The tap approves exactly that extension, its own return address (`https://<id>.chromiumapp.org/`) and those scopes, nothing else.
2. The window returns to the extension with a one-time code (single use, 60 seconds). The extension trades it, with its PKCE verifier, at `POST /api/ext/v1/token` for a token.
3. The token works for **15 minutes**, only on `/api/ext/v1/*`, and only for its scopes: `capture` (pins and capture proposals), `codex-upload` (files into the Codex as outside data), `digest-read` (the digest, tiles, orient card, brief text and ticket status). There is no refresh token: when it ends, Connect again is one more tap.

The token is shown once, in that one reply, and is stored only as its SHA-256 (`auth/ext.json` in the data dir). It is not a Portal session and not an agent token: the Portal routes and the MCP door refuse it, and the extension door refuses a Portal cookie, an agent token, and any `Origin` but a listed extension's. Every call is checked against the store, so ending a token under **Security** (or removing the extension's id here, or removing the passkey that approved it) stops it at once. Calls are logged with the token's short id, never the token.

Why: the extension can capture what you see without ever holding a passkey or a long-lived secret, and only extensions you listed can ask.
