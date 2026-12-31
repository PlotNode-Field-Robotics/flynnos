---
id: security
kind: web-screen
summary: Shows who and what can get into your Portal, and lets you take any of it away: passkeys, signed-in devices, agent tokens and the Chrome extension
spec_hash: 610c0a653d065625
---

# security

Address: `/security`

Security lists everything that can get into the Portal. It shows names and dates, never a secret. Open it from Settings, from Profile, or from All screens (shortcut `g y`).

## What you can do

- **See your Passkeys.** Each shows its name, when it was added and last used, and "synced" if it is backed up. Remove asks for a fresh passkey check ("Remove with a passkey check"). The last passkey cannot be removed, or you would be locked out.
- **Add a passkey.** Name the new device (up to 40 characters) and press Add the passkey. You are asked twice: first to check it is you, with a passkey you already have (a tablet or computer without one can use your phone), then to make the new passkey with Face ID, Touch ID, a fingerprint or a security key.
- **See who is Signed in now.** Each row says "This device" or "Another device", the passkey it used, and when it started and was last seen. End signs another device out, with no extra check. The row's id is the one the owner command `flynnosd owner approval-device` takes.
- **Check Agent tokens.** Each shows its label, the agent, what it may do, who approved it, and when it was last used. Revoke asks for a fresh passkey check ("Revoke with a passkey check").
- **Check the Chrome extension.** Each live token shows its rights, when it was connected, and when it ends. End stops it now with no extra check. End all shows when there is more than one.
- **Sign out.** Sign out ends this session. Sign out everywhere ends every session, including this one, after you confirm with "Yes, sign out everywhere". Passkeys stay. Signing out also removes the copy of the item list and the kept articles from this device, in every open tab. Saved views, with their search words, are kept on purpose.

If captures are still waiting to send, signing out first says "N unsent captures will be lost" and offers Sign out and lose them or Cancel. They are kept only on this device, and signing out is the only thing that clears them.

## Example

Your phone is lost. The owner makes a recovery link on the server and you open it on the new phone. On Security, you press Remove next to the old phone's passkey and answer Face ID. Then you press End next to the old phone under Signed in now.

## When something goes wrong

- **Offline or no answer:** the page says "Cannot load this page. Check the connection and open it again." A change that cannot reach the server shows the reason and changes nothing.
- **The last passkey:** removing it is refused. Add another first.
- **Passkey check cancelled:** nothing changes. Press the button again.

## See also

- [Enrol](../web-screen/enrol.md): make a passkey from a recovery link
- [Ext authorize](../web-screen/ext-authorize.md): how an extension connects
- [Approve](../web-screen/approve.md): the iPhone that approves power changes
- [Capture](../web-screen/capture.md): the unsent captures
- [flynnosd owner approval-device](../cli/flynnosd_owner_approval-device.md): choose the approval iPhone
