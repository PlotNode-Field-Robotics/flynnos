---
id: enrol
kind: web-screen
summary: Make a passkey from a one-time link in the address
spec_hash: edefcd66b45c0d98
---

# enrol

Where a one-time link makes a passkey, at `/enrol`. The owner makes the link on the server (`sudo flynnosd owner portal-enrol-link`; add `--recovery` to get back in) and you open it on the device that should hold the passkey. Name the device, tap **Make the passkey**, answer Face ID or Touch ID.

- The link is in the address after the `#`. The browser never sends that part to a server. The page reads it once, removes it from the address bar and the history, keeps it in memory only, and sends it in exactly one place: the body of the two enrol calls. It is never shown, logged or stored, so reloading the page needs the link again.
- A link works once and for 15 minutes. A used, expired or cut-short link gets a plain message, not a code.
- The browser's own global history (the list of sites you visited) may still keep the full address with the link. That is why the link is single-use and lasts only 15 minutes: once used or expired it opens nothing.
- If this device is already signed in, the page does not use the link; it points to Security, Add a passkey.
- A recovery link signs out every other device and, unless the owner kept them, removes the old passkeys, so a lost device stops working. The page says so before you press the button. A link never approves anything by itself.

Why: the first passkey has to come from someone already trusted (the owner at the server), and a link in the `#` part cannot leak through a server log or a Referer header.
