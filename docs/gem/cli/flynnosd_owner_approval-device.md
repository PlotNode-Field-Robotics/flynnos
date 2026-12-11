---
id: flynnosd owner approval-device
kind: cli
summary: flynnosd owner approval-device [SESSION | clear]
spec_hash: 3f08d5eb93d2734f
---

# flynnosd owner approval-device

Says which signed-in Portal session may approve or deny a power-equipment change (the approval page, `/approve/<id>`), and changes it. That session should be your iPhone's. It runs as the owner on this box (`sudo`, local root, like the other `owner` commands) and is never reachable over MCP or HTTP.

```
sudo flynnosd owner approval-device                 # show the binding and the signed-in sessions
sudo flynnosd owner approval-device 0a0b0c0d0e0f    # bind that session (the iPhone's)
sudo flynnosd owner approval-device clear           # nobody may approve
```

- **Finding the iPhone's session:** on the iPhone, open Security. Under "Signed in now", the row that says "This device" ends with its id. The list this command prints shows the same ids, with each session's passkey name and address.
- **One session at a time.** Binding another replaces the old one.
- **It ends with the session.** Signing out on the phone, ending that session, removing its passkey, or the session timing out ends the binding too; signing in again makes a new session, so bind again.
- **Until a session is bound, nobody can approve**, and agent-proposed power changes stay waiting until they expire.

Why: passkeys sync between your iPhone and your Mac, so a passkey check alone cannot tell them apart. The session can. Approving from the Mac is refused on purpose (its passkey prompt can fall back to a password, and a browser there can be driven by software). Binding through the owner path means a web page can never choose the device.
