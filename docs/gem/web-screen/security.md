---
id: security
kind: web-screen
summary: Passkeys, signed-in devices and agent tokens; revoke; sign out
spec_hash: 83b4b58f48429cb6
---

# security

Passkeys, who is signed in, and agent tokens, at `/security` (More, then Security). Each list shows names and dates, never a secret.

- **Passkeys:** each device's passkey with when it was added and last used. **Remove** asks for a fresh Face ID check first. The last passkey cannot be removed (you would be locked out). **Add a passkey** also asks for a fresh check, then makes the new one.
- **Signed in now:** this device and any others, with when they last did something. **End** signs another device out (no extra check).
- **Agent tokens:** what each agent may do and when it last did. **Revoke** asks for a fresh Face ID check.
- **Sign out** ends this session. **Sign out everywhere** ends every session, after you confirm. If captures are still waiting to send (see Capture), both first warn how many will be lost, because they are kept only on this device; Cancel keeps them, and signing out is the only thing that clears them.

Example: a phone is lost. Make a recovery link on the server, open it on the new phone, then on this page remove the old passkey and end the old session.

Why: you should see exactly who and what can get into your Portal, and take any of it away from your phone. A fresh check means a stolen, still-signed-in phone cannot quietly remove your passkeys. Every action here has a visible button (touch first), and a shortcut only as a desktop extra.
