---
id: signin
kind: web-screen
summary: The door to the Portal: one button that signs you in with a passkey, with no name or password to type
spec_hash: 989384e516ceca30
---

# signin

Address: `/signin`

Sign in is what you see when you are not signed in. Your phone or Mac holds a passkey for this site, so you press one button and answer Face ID or Touch ID. There is nothing to type and no password to leak.

## What you can do

- **Sign in.** Press Sign in with a passkey. While the phone asks, the button reads "Waiting for your passkey". When it works, the Portal opens by itself.
- **Read the line above the button.** It says "Checking the door", "Signed out", "Cannot reach the server" or "Signed in".
- **Try again.** When the server cannot be reached, Try again asks once more.
- **Get back in.** Open "Lost your device, or never signed in here?". It says the owner makes a one-time link on the server with `flynnosd owner portal-enrol-link`, and `--recovery` is the form to get back in. You open that link on the device you want to use. The link works once and lasts 15 minutes. A recovery link signs out every other device and, unless the owner asks to keep them, removes the old passkeys.

## Example

You open the Portal on your phone and land on Sign in. You press Sign in with a passkey, look at the phone for Face ID, and Home opens.

## When something goes wrong

- **Offline or no answer:** the line says "Cannot reach the server" and Try again appears. Nothing personal is shown.
- **Saved copies could not be removed:** after signing out, a message says so and the offline articles are not listed. Reload to try again, or clear this site's data in the browser.
- **No passkey support:** "This browser cannot use passkeys here. Open FlynnOS in Safari or Chrome at its own https address."
- **The check fails or is cancelled:** a short message says what happened, and you press the button again.

## See also

- [Enrol](../web-screen/enrol.md): make a passkey from a one-time link
- [Security](../web-screen/security.md): your passkeys and devices
- [Home](../web-screen/home.md): where you land
- [flynnosd owner portal-enrol-link](../cli/flynnosd_owner_portal-enrol-link.md): how the owner makes a link
