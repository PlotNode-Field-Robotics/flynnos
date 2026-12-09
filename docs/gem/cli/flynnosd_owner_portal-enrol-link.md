---
id: flynnosd owner portal-enrol-link
kind: cli
summary: flynnosd owner portal-enrol-link [--recovery] [--keep-other-passkeys]
spec_hash: 3a1b78384032c514
---

# flynnosd owner portal-enrol-link

Prints a one-time link that lets a device enrol a passkey on the Portal. This is the only way the first passkey is ever made, and the way back in if every device is lost. It runs as the owner on this box (`sudo`, local root, like the other `owner` commands) and is never reachable over MCP or HTTP.

```
sudo flynnosd owner portal-enrol-link                    # the first passkey
sudo flynnosd owner portal-enrol-link --recovery         # a way back in
sudo flynnosd owner portal-enrol-link --recovery --keep-other-passkeys   # add a device
```

What it prints is `https://<sign-in host>/enrol#<link>`: the sign-in host is the first name in `[portal] hosts`, and the link lives after the `#`, so it never goes to a server log. Open it on the device that should hold the passkey. The page reads the link from the address and runs the enrol steps (`POST /api/v1/auth/enrol/begin` then `enrol/finish`).

- **The link works once and for 15 minutes.** A wrong try burns one of five; the link dies at the fifth. Up to five links may be open at once; the oldest goes first.
- **Without a flag** it is the first-passkey link. It is refused once any passkey exists ("use --recovery").
- **`--recovery`** makes a recovery link. Using it signs out every other session and, by default, removes every passkey that existed before, so a lost or stolen device stops working. It approves nothing by itself: a session is never an approval.
- **`--keep-other-passkeys`** (with `--recovery` only) keeps the existing passkeys and just adds this device, still signing out every other session.

The link is a secret for those 15 minutes: anyone who holds it can enrol a passkey. It is shown here once, on your terminal; it is not logged and not stored (only its hash is). If the service has no sign-in host (`[portal]` missing or `hosts` empty) the command says so and prints nothing.

Why: the first passkey must come from someone who is already trusted, and being root on this box is that proof until the Portal itself can vouch for an owner (RL-55). A recovery link removes old passkeys by default because the usual reason to need one is a lost device.
