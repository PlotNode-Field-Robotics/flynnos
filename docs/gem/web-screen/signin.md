---
id: signin
kind: web-screen
summary: Sign in with a passkey (Face ID or Touch ID), no name typed
spec_hash: 989384e516ceca30
---

# signin

The page you see when you are not signed in, at `/signin`. One big button, **Sign in with a passkey**: your phone asks for Face ID (a Mac asks for Touch ID) and you are in. You never type a name or a password; the phone offers the passkey it holds for this site.

- Open the app signed out, or tap a link to any page: you land here, and after sign-in you go on to the page you wanted.
- If the server cannot be reached the page says so and offers **Try again**. It never shows anything personal.
- **Lost your device?** The page explains the way back: the owner makes a one-time recovery link on the server, and you open it on a device you trust (see `web-screen/enrol`).

Why: the Portal always asks for a sign-in, even at home (RL-57). A passkey cannot be phished and there is no password to leak. Touch targets are at least 44 px, so it works with a thumb.
