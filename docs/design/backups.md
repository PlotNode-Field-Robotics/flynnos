# FlynnOS backups

Status: **decided (F-039), the first stage is the arrangement below.** The nightly job and the Mac pull are small scripts on ARCADE and on the Mac; they are not code in this repository, so this page is the description they follow, and `docs/runbooks/restore-sea.md` is how to use a backup. Later stages (Cloudflare, USB sticks) are not built. Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 16:43 and 17:19).

## What is backed up

The ledger: the Sea of Possibilities tickets, assets, links, comments, attachments' records and everything else FlynnOS keeps, as one `flynnosx` export (`flynnosd export`). The export carries a checksum per file and one for the whole stream, and `flynnosd import` verifies both and replays the DISC hash chain before it reports success. The ledger is append-only and hash-chained, so a good export is also proof it was not altered.

**Never in a backup (F-039 #5):** the `auth/` folder (remote grants and the PIN hash, #162) and the secrets store `<data>/secrets/` (0700, never exported, `docs/design/remote-mcp.md`, `docs/design/devices.md` §9). After a restore, the PIN is set again and device credentials are added again; nothing secret rides in a backup file. Config is separate: generations in the config state dir (`docs/design/config.md`); `flynnos.toml` names secrets but never holds one.

## Stage 1: ARCADE nightly, then the Mac pulls (now)

1. **03:17 on ARCADE:** a nightly job makes a verified export of the Sea ledger. "Verified" means the export is checked (its checksums and the chain) before it counts. **Suggestion** (not decided): a failed check keeps the previous file and reports. The last **14** verified exports are kept, older ones removed.
2. **04:17 on the Mac:** the Mac pulls the newest export over SSH (the same keys-only home-network path as everything else, F-029) and **verifies its sha256**. **Suggestion:** compare it with the value ARCADE computed when it made the file, and discard and report a file that does not match.
3. Two copies exist after each night: ARCADE's 14 and the Mac's.
4. **Suggestion:** a missed night should be visible. PORTAL's System panel has a backup placeholder that says "not collected yet" until #212 fills it.

## Later stages (not built)

- **Cloudflare.** An **encrypted** copy goes to Flynn's Cloudflare account (the one that serves the external MCP). Needs its own design page before it is built (key handling, retention, how a restore finds the key).
- **Knowledge Store on USB.** Flynn wants the Knowledge Store compressed onto two 128 GB sticks: one stays plugged into ARCADE, the other is swapped in for each backup and kept disconnected in a drawer afterwards. Large files (ROMs, big photo sets) may outgrow a stick; moving heavy files to a NAS and linking them from the article is a later option (F-034 #5). Design comes with the Knowledge Store design, which Flynn wants to discuss first.

## Restore drill

A backup nobody has restored is a guess. Once a quarter, and after any change to the export format, Claude runs the drill in `docs/runbooks/restore-sea.md` on a scratch data dir (never the live one): import the newest Mac copy with its `--sha256`, start a throwaway service on it, compare the ledger head and the ticket count with the live box, then delete the scratch dir. The result goes in a Sea ticket.

## Related

`docs/runbooks/restore-sea.md` (the restore steps), `docs/design/config.md` (config is restored from generations, not from this), F-028 and `docs/proofs/chain-tamper.md` (why a changed ledger has a different head).
