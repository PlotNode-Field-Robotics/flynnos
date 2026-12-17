---
id: ext-authorize
kind: web-screen
summary: Where the FlynnOS Chrome extension asks to connect and you allow it with one Face ID tap
spec_hash: b7c7359cb04ca079
---

# ext-authorize

Address: `/ext/authorize`

You do not open this page yourself. The extension's Connect button opens it in a small window, with its request in the address. It lists what the extension would be able to do, and you allow or refuse with one tap.

## What you can do

- **Read what it may do.** The page says "The extension will be able to, for 30 minutes" and lists up to three things: pin chats and save selected text as proposals for you to confirm, put pages and files into the Codex marked as outside data, and read your digest, tiles, the orient card and ticket status. It also says what it cannot do: sign in to the Portal, confirm anything, edit tickets or read your chats. The first eight letters of the extension's id are shown.
- **Allow.** Allow with Face ID asks for one passkey tap, made for this exact request. The window goes back to the extension and says "Connected. You can close this window."
- **Cancel.** Cancel tells the extension no.
- **End it early.** You can end it any time under Security.

The extension must be listed in the `extension_ids` setting, ask to return only to its own address, and ask only for known rights. Otherwise the page says so and nothing is shared. The page works signed out, because the passkey tap is the proof.

## Example

The extension's side panel says "Portal not connected". You press Connect, a small window opens, and you tap Allow with Face ID. The digest shows in the panel. Thirty minutes later the panel asks again.

## When something goes wrong

- **Opened by hand:** "This page is opened by the FlynnOS extension. Use its Connect button instead."
- **Offline or the server says no:** the page shows a short reason and nothing is shared. After a failed try it gets a fresh request, so you can tap again.
- **No passkey support:** "This browser cannot use passkeys here. Open FlynnOS in Chrome at its own https address."

## See also

- [Security](../web-screen/security.md): end an extension's access
- [Sign in](../web-screen/signin.md): the usual way in
- [portal.extension_ids](../settings/flynnosd.portal.md): which extensions may connect
