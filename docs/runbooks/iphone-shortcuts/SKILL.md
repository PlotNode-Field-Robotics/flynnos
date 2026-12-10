---
name: iphone-shortcuts
description: Set up the two iPhone Shortcuts (Orient Claude and Capture) that reach FlynnOS on ARCADE over SSH with one pinned key each. Use when adding, rotating or removing a phone Shortcut key.
metadata:
  flynnos-catalogue: runbook
---
# Runbook: iPhone Shortcuts over SSH ("Orient Claude" and "Capture")

Use this to give the iPhone two one-tap Shortcuts that talk to FlynnOS on ARCADE over the home network (FT-208):

- **Orient Claude** runs the `card` door: it returns the signed orientation card, which the Shortcut hands to Ask Claude so a fresh chat starts oriented.
- **Capture** runs the `capture` door: you speak or type one line, it is filed as one capture, and the Shortcut shows its id.

Each Shortcut has **its own key**, and each key is pinned on ARCADE to one verb (`flynnos-mcp --shortcut card|capture`, GEM `flynnos-mcp --shortcut`). The card key can only read the card. The capture key can only file a capture. Neither can run a shell, take arguments, or reach any other tool, so a lost phone key can do no more than its one job (and you remove it by deleting one line).

**Rules:** the private keys are made **on the phone** and never leave it; only the public key line (`ssh-ed25519 AAAA...`) crosses over, and it is not a secret. No key, host name or address goes in this file, a ticket, a commit or a chat: replace each `<placeholder>` on your own devices. Claude does not do the phone steps and does not write `flynnos.toml`; the key pins go in with `flynnos apply` (RL-47).

## You need

- The iPhone on the home network (or the tailnet), with the Shortcuts app and the Claude app (it provides the "Ask Claude" action).
- A shell on ARCADE with sudo, and the `flynnos-mcp` binary at `/usr/local/bin/flynnos-mcp` from the ARCADE build that includes `--shortcut` (`flynnos-mcp --help` lists it).
- ARCADE's SSH server set to `ExposeAuthInfo yes` for the service user (the same setting the desktop keys use), so the key a Shortcut signs in with is its identity.
- `<arcade-host>`: the name or address the phone uses for ARCADE. `<service-user>`: the account that runs `flynnosd` (the forced commands live in its `~/.ssh/authorized_keys`). `<phone-network>`: the address range the phone connects from, for the key's `from=` limit.

## Steps

### 1. Make the two keys on the phone

Do this once per Shortcut (two keys in all; never reuse one key for both).

1. In Shortcuts, create a new Shortcut named **Orient Claude**. Add the action **Run Script Over SSH**.
2. Fill in **Host** `<arcade-host>`, **Port** 22, **User** `<service-user>`.
3. Set **Authentication** to **SSH Key** and choose to **generate a new key** (the exact wording varies by iOS version). Use an ed25519 key if asked.
4. Copy the **public** key (never the private one) and send it to yourself, for example with AirDrop or Notes on the Mac. It is one line starting `ssh-ed25519`. Call it `<card-public-key>`.
5. Repeat in a second new Shortcut named **Capture**, with its own new key: `<capture-public-key>`.

### 2. Add the two public keys on ARCADE (by hand, as the admin)

On the Mac or on ARCADE, get each key's fingerprint, which is public: `ssh-keygen -lf <file holding the public key line>`. Write them down as `<card-fp>` and `<capture-fp>` (`SHA256:...`).

Add two lines to the service user's `~/.ssh/authorized_keys`, one line each. Each starts with `restrict`, so the key cannot forward ports or open a shell, and `from=` keeps it to the phone's network:

```
restrict,from="<phone-network>",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-card --shortcut card" <card-public-key>
restrict,from="<phone-network>",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent phone-capture --shortcut capture" <capture-public-key>
```

Check them: `flynnos bridge doctor` (run as the service user) warns about a Shortcut line that lacks `restrict`.

### 3. Pin each key to its agent with `flynnos apply`

The two agent names `phone-card` and `phone-capture` are listed with their fingerprints, so the key itself says who is writing. In `flynnos.toml` add, under the sextant keys of the service (the same table the desktop keys are in):

```toml
[service.sextant.ssh_keys]
phone-card = "<card-fp>"
phone-capture = "<capture-fp>"
```

Then preview and apply (the change is recorded through the ledger, with a reason):

```
flynnos apply --dry-run
sudo flynnos apply --yes --why "pin the two iPhone Shortcut keys"
```

If the service's `ssh_identity` is `enforce`, an unlisted key is refused, so do this step before the first run; in `warn` the first run works and the log says the key is not listed.

### 4. Build "Orient Claude" on the phone

In the Shortcut from step 1, set the **Run Script Over SSH** action's **Script** to exactly:

```
card
```

Leave **Input** empty. The result is one line of JSON: the signed card. Then add the Claude app's **Ask Claude** action and give it a message that starts with a sentence such as "Orient from this FlynnOS card, then wait for me." followed by the **Shell Script Result**. Run it once from the Shortcuts app; the first run asks you to trust the host key.

The card is a read: it changes nothing in FlynnOS.

### 5. Build "Capture" on the phone

In the second Shortcut, add **Ask for Input** first (type **Text**, one line; dictation is fine), then set the **Run Script Over SSH** action's **Script** to exactly:

```
capture
```

and its **Input** to the **Provided Input** from Ask for Input. Add **Show Result** (or **Show Notification**) with the **Shell Script Result**, which is the new item id.

What the door accepts: one line of plain text, at most 200 characters. It refuses a second line, a control character, text that is not valid UTF-8, an empty line and anything over the size bound; then it prints one line saying why, files nothing, and the Shortcut shows that message. Sending the same line again the same day (a retry after a bad signal) files once and shows the same id.

### 6. Check each one

1. Run **Orient Claude**: Ask Claude opens with the card text in it.
2. Run **Capture** with a harmless line. On the Mac or in Claude, `find` it: it shows as one new capture written by `phone-capture`.
3. Optional proof the doors are narrow: in a scratch Shortcut, set the card key's script to `capture` (or the capture key's to `card`): both are refused with "this key runs only ..." and nothing changes.

## Rotate or remove a key

- **Lost or replaced phone, or a doubt about a key:** delete that key's line from `authorized_keys` (the door is closed at once), remove its line under `[service.sextant.ssh_keys]` with `flynnos apply`, and make a new key on the phone (step 1) for the Shortcut.
- **Roll back everything:** remove both lines and both pins. Nothing else on ARCADE was changed by this runbook.

## What this door does not do

- It does not use `flynnos-bridge`, MCP or a session: each run is one short connection. A phone away from home is out of reach unless it is on the tailnet; there is no offline mode here.
- Capture files a capture only; to edit, close or link the item, use Claude or the Portal.
- The card is the card, not a brief: it carries the goal, the top rules and the cursor, not the whole picture. Once oriented, Claude can call `brief` for the whole picture.
