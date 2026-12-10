---
id: ext-authorize
kind: web-screen
summary: Connect the Chrome extension: one passkey tap approves its listed scopes for 15 minutes
spec_hash: faab6f943adfd203
---

# ext-authorize

Where the FlynnOS Chrome extension connects, at `/ext/authorize`. You do not open it yourself: the extension's **Connect** button opens it in a small window with the request in the address.

- The page asks the server to check the request first: the extension must be listed in `[portal] extension_ids`, ask to come back to its own address, and ask only for known scopes. Otherwise it says so and nothing is shared.
- It lists, in plain words, what the extension will be able to do for 15 minutes (pin chats and capture proposals, put files into the Codex as outside data, read the digest), and what it never can (sign in to the Portal, confirm anything, edit tickets, read chats).
- **Allow with Face ID** asks for one passkey tap. The tap is bound to exactly this request. The window then goes back to the extension with a one-time code, and the extension gets its token. **Cancel** tells the extension no.
- No secret is shown or kept on this page. It works signed out: the tap itself is the proof.

Example: the side panel says "Portal not connected". Tap Connect, then Face ID: the digest shows. Fifteen minutes later it asks again.

Why: the passkey stays on the Portal, and the extension only ever holds a short-lived token for the few things it needs.
