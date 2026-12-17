---
id: enrol
kind: web-screen
summary: Where a one-time link from the owner turns into a passkey on the device you are holding
spec_hash: edefcd66b45c0d98
---

# enrol

Address: `/enrol`

Enrol makes the first passkey on a device, or a new one after you lost a device. The owner makes a one-time link on the server with `flynnosd owner portal-enrol-link` (add `--recovery` to get back in). You open that whole link on the device that should hold the passkey.

## What you can do

- **Name the device.** The box "Name this device" starts as "This device" and takes up to 40 characters.
- **Make the passkey.** Press Make the passkey and answer Face ID or Touch ID. While it waits, the button reads "Waiting for your passkey". When it works, you are signed in and sent on.
- **Go back.** Back to sign in returns to the sign-in page.

The link lives after the `#` in the address, which the browser never sends to a server. The page reads it once, removes it from the address bar, and keeps it in memory. Reloading needs the link again. A link works once and lasts 15 minutes. A recovery link signs out every other device and may remove the old passkeys, and the page says so before you press the button. A link never approves anything by itself.

## Example

You lost your phone. The owner makes a recovery link at the server and sends it to your new phone. You open it, name the device "New phone", press Make the passkey, and answer Face ID. You are signed in on the new phone, and the old one is signed out.

## When something goes wrong

- **No link or a cut-short link:** the page says it needs a one-time link, or that the link may have been cut short when copied. Open the whole link, including the part after the `#`.
- **Used or expired:** you get a plain message and nothing changes. Ask the owner for a new link.
- **Already signed in:** the page does not use the link. It points you to Security, then Add a passkey.
- **Offline:** the passkey cannot be made without the server. The page shows what went wrong, and you press the button again later.

## See also

- [Sign in](../web-screen/signin.md): the page you use every day
- [Security](../web-screen/security.md): add or remove passkeys
- [flynnosd owner portal-enrol-link](../cli/flynnosd_owner_portal-enrol-link.md): how the owner makes the link
