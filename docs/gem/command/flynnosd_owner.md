---
id: flynnosd owner
kind: command
summary: Do the things only you, the owner, may do, from a terminal on the FlynnOS machine
spec_hash: 6e520b9e7262fd41
---

# flynnosd owner

`flynnosd owner` is how you act as the owner from the machine that runs FlynnOS. Some things are yours alone: adding a top-level ticket category, saying yes to a rule, an instruction or a procedure an agent proposed, making the first Portal passkey, and choosing which phone may approve power-equipment changes. The Portal does most of these with a passkey. These commands are the way when you are at the box, and the only way to make the very first passkey.

Read this first. The proof is only that you are root on this machine, so these commands need `sudo`. Anyone who is root there, including an agent that has `sudo`, can act as the owner with them. It is a stand-in until a hardware key exists. Every change is written to the ledger as agent `owner` on the CLI channel, with a session like `cli:local-root:<random>`, so you can see afterwards how it was done. The commands are never reachable over MCP or HTTP.

The commands ask the running service to do the work, through a private socket in its run folder, because the service is the only writer of the ledger. So the service must be running; if it is not, they say `cannot reach the service's owner socket` and stop. Without root they say `` `owner` takes local root only ``. Give the same `--config` or `--data-dir` as the service when you do not use the defaults (see [flynnosd](../command/flynnosd.md)).

## Commands

### flynnosd owner add-category
<!-- gem: cli/flynnosd owner add-category | a6aa18b4b7492db7 -->

Use: `flynnosd owner add-category CODE LABEL`

Adds a ticket category, which is a shelf that tickets sit on. Agents can only add second-level ones (`area.sub`); a top-level one is yours (rule TK-010).

Changes: adds one category to the ledger. A code that is taken, or not valid, writes nothing and the reason is printed. A code is lower-case letters, digits and hyphens, up to 40 characters, as `area` or `area.sub`. The label is 1 to 80 characters.

```
sudo flynnosd owner add-category home Home
```

On success it prints `applied 1 op(s) as the owner (proof local-root); created: ...` with the new item's id.

### flynnosd owner apply
<!-- gem: cli/flynnosd owner apply | dcbb8695a73de87f -->

Use: `flynnosd owner apply FILE`

Plans and applies a file of changes as the owner, all or nothing.

Changes: whatever the ops in the file do. The rules still judge every op; being the owner only lifts the owner-only ones.

The file is a JSON list of ops, or `{"ops": [...]}` as the `plan` tool takes it. If one op has a problem, nothing is written and each problem is printed with its path and a fix when there is one. A file is applied once: run it again, say after the command gave up waiting, and it answers that it was already applied. To apply the same ops again on purpose, change the file (a blank line is enough).

```
sudo flynnosd owner apply ops.json
```

```
[{"op":"add_category","code":"home","label":"Home"},
 {"op":"add_category","code":"life","label":"Life"}]
```

On success it prints `applied 2 op(s) as the owner (proof local-root); created: ...`.

### flynnosd owner backfill-status-links
<!-- gem: cli/flynnosd owner backfill-status-links | 21046eb62badafd5 -->

Use: `flynnosd owner backfill-status-links [apply]`

Links the status updates saved before FT-2023 to what their text names, the way saving one does now. One update links at most 40 items: the command names each update whose text names more, and how many. A text link somebody removed with `unlink` is not counted and not made again.

Changes: without `apply`, nothing; it prints how many links are missing. With `apply` it adds them, 100 at a time, with a line for each batch and a final count. The text of an update is never changed and a link that is there already is skipped, so if it stops part way, run it again.

```
sudo flynnosd owner backfill-status-links
sudo flynnosd owner backfill-status-links apply
```

### flynnosd owner show
<!-- gem: cli/flynnosd owner show | fab151450ae416a9 -->

Use: `flynnosd owner show ID [PATH]`

Prints a procedure, rule or instruction the way you would confirm it, so that what you confirm is what you read. For a rule or instruction it prints every field, its version and the `owner confirm` command; the rest of this section is about procedures. When it finds hidden characters, in any of the three, it prints no confirm command; with `PATH` it still checks a procedure's other files and warns about them.

Changes: nothing, it only looks.

It prints the procedure's state, name and version, who proposed it, what work the brief names it for, every file with its size and hash, the keys at the top of its `SKILL.md`, the text of every file, and its digest. With a file path after the id it prints just that file in full, and lists the others.

Read the lines that start with `!!!` before you confirm. They flag: `allowed-tools` is set (the skill asks to run tools without asking); hidden characters in the text, each shown as `<U+XXXX>` (do not confirm); a file that cannot be shown or is refused when served; a `SKILL.md` that fails its check; a record whose digest is not its own. A file too big to show says `NOT SHOWN` and gives the command that prints it alone: read it first.

```
sudo flynnosd owner show PRC-3
sudo flynnosd owner show PRC-3 references/steps.md
```

The last lines are `digest: sha256:...` and, unless hidden characters were found, the exact `owner confirm` command.

### flynnosd owner confirm
<!-- gem: cli/flynnosd owner confirm | c3809b2db6d89050 -->

Use: `flynnosd owner confirm ID [DIGEST|v:N]`

Says yes to one proposed rule, instruction or procedure.

Changes: makes it live. You confirm what you read. A procedure needs its digest, copied from `owner show`. Without it, or if the procedure changed since, the confirm is refused; so is one whose record changes in any way, even a tag, while the confirm is being applied. Confirming a procedure by its id alone prints `needs the digest you read`.

A rule or instruction is confirmed with the version `owner show` printed, like `v:3`, given where the digest goes. By its id alone it prints the text and that command and confirms nothing. When hidden characters are found, `owner show` prints no ready-to-paste confirm command, and neither does a confirm by id alone. If the record changed in any way since that version, even a tag, the confirm is refused. In an `owner apply` file, a `confirm` op on a rule or instruction needs `expected_version`. If a confirmed one was edited since, `owner show` says `changed since confirmed`.

It is the same as `owner apply` with a `confirm` op. To undo a confirm, retire the item with `owner apply` and a `retire` op; it stops being served at once and never comes back, and a fix is a new version.

```
sudo flynnosd owner confirm RL-12 v:3
sudo flynnosd owner confirm PRC-3 sha256:0123456789abcdef
```

### flynnosd owner portal-enrol-link
<!-- gem: cli/flynnosd owner portal-enrol-link | 3a1b78384032c514 -->

Use: `flynnosd owner portal-enrol-link [--recovery] [--keep-other-passkeys]`

Prints a one-time link that lets a device add a passkey to the Portal. It is the only way the first passkey is made, and the way back in if every device is lost.

Changes: creates a link that is valid for 15 minutes. Nothing else changes until someone uses it. The link is not logged and not stored (only its hash is). Anyone who holds it can add a passkey until it is used or runs out, so show it to nobody. Treat the terminal as private.

It prints `https://<sign-in host>/enrol#<link>`. The sign-in host is the first name in `hosts` of the `[portal]` settings, and the link sits after the `#`, so it never reaches a server log. Open it on the device that should hold the passkey. A wrong try uses up one of five; the link dies at the fifth. Up to five links can be open at once, and the oldest goes first.

Without a flag it makes the first-passkey link, and it is refused once any passkey exists (`use --recovery`). With `--recovery` it makes a recovery link. With no `[portal]` listen and hosts set, it says that Portal sign-in is off and prints nothing.

```
sudo flynnosd owner portal-enrol-link
sudo flynnosd owner portal-enrol-link --recovery
```

### flynnosd owner approval-device
<!-- gem: cli/flynnosd owner approval-device | 3f08d5eb93d2734f -->

Use: `flynnosd owner approval-device [SESSION | clear]`

Says which signed-in Portal session may approve or deny a power-equipment change, and changes it. That session should be your phone's.

Changes: with no argument, nothing, it only lists. With a session id it binds that session; with `clear` nobody may approve.

Until a session is bound, nobody can approve, and power changes that agents propose stay waiting. Only one session is bound at a time: binding another replaces it. The binding ends when that session ends (you sign out, the passkey is removed, or the session times out); signing in again makes a new session, so bind again. An id that no signed-in session has is refused.

To find your phone's session: on the phone open the Security screen; the row marked as this device ends with its id. The list printed here shows the same ids, with the passkey name and where each is from. An id is letters and digits, up to 64.

```
sudo flynnosd owner approval-device
sudo flynnosd owner approval-device 0a0b0c0d0e0f
sudo flynnosd owner approval-device clear
```

### flynnosd owner kora
<!-- gem: cli/flynnosd owner kora | 118e8a3f96ae1cb2 -->

Use: `flynnosd owner kora [keys | accept DEVICE FP | refuse DEVICE FP | revoke DEVICE | grants | grant accept WATCHER FP | grant refuse WATCHER FP | grant revoke WATCHER]`

Looks after the keys of Kora's Tentacles, and the watcher grants. A Tentacle that sends its first report is listed as waiting, with its device and the short fingerprint of its key. Nothing it sends is used until you accept it here.

Changes: with no argument or `keys`, nothing, it only lists the keys and Kora's own key. `accept` enrols the waiting key for that device (a key accepted before for the device is replaced); `refuse` turns a waiting key away; `revoke` stops the device's enrolled key. Only a ready device record can have a key accepted.

Compare the fingerprint with the one the Tentacle prints on its device (`tentacle pubkey`) before you accept. The first 8 characters are enough to name it, but they must match only one waiting key. When Kora is off the command says so.

It also looks after watcher grants: a watcher's Tentacle asking to report about devices that can't run one, such as TV sticks. `grants` lists them, each with its watcher, the devices it would report about, how it looks at them (`probe`, `ha_state`, `adb`) and its whole fingerprint. `grant accept` makes a waiting grant active and prints back exactly what it allows; `grant refuse` turns one away; `grant revoke` ends a watcher's active grant. Accept and refuse take the whole 16-character fingerprint, not a prefix. A grant only lets the watcher report about those devices, never act on them, and it ends when the watcher's key is replaced or revoked. If the key file cannot be written, `accept` and `refuse` change nothing and say so; `revoke` stops trusting the key at once and tells you to run it again, because a restart would bring it back.

```
sudo flynnosd owner kora
sudo flynnosd owner kora accept DV-13 0a1b2c3d
sudo flynnosd owner kora revoke DV-13
sudo flynnosd owner kora grants
sudo flynnosd owner kora grant accept DV-6 0a1b2c3d4e5f6a7b
sudo flynnosd owner kora grant revoke DV-6
```

## Options

### flynnosd --recovery
<!-- gem: cli/flynnosd --recovery | 42b20c811e228491 -->

Use: `--recovery`: owner portal-enrol-link, make a recovery link (signs out every session and removes the other passkeys) instead of the first-passkey link

For `owner portal-enrol-link`: make a recovery link instead of the first-passkey link, for when a device is lost or stolen or no passkey works any more.

Using the link signs out every other session and, unless you also give `--keep-other-passkeys`, removes every passkey that existed before, so a lost device stops working. It approves nothing by itself.

```
sudo flynnosd owner portal-enrol-link --recovery
```

### flynnosd --keep-other-passkeys
<!-- gem: cli/flynnosd --keep-other-passkeys | ee3dedf21a135591 -->

Use: `--keep-other-passkeys`: owner portal-enrol-link --recovery, keep the existing passkeys (add a device) instead of removing them

For `owner portal-enrol-link --recovery`: keep the passkeys that exist and only add the new one. Every other session is still signed out. Use it to add a second device when nothing is lost. Without `--recovery` it is refused.

```
sudo flynnosd owner portal-enrol-link --recovery --keep-other-passkeys
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes
