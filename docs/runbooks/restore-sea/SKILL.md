---
name: restore-sea
description: Restore the Sea ledger from a verified backup export into an empty data dir. Use when ARCADE's data is lost or damaged, when moving FlynnOS to a new box, and for the restore drill.
metadata:
  flynnos-catalogue: runbook
---
# Runbook: restore the Sea ledger from a backup

Use this when ARCADE's data is lost or damaged, when moving FlynnOS to a new box, and for the restore drill (`docs/design/backups.md`). It restores the ledger (tickets, assets, links, attachments' records). It does not restore secrets or remote grants: those are never in a backup (F-039 #5).

**Rule:** import only into an **empty** data dir. `flynnosd import` refuses a non-empty one, so a restore can never mix with live data. For a drill, use a scratch data dir, never the live one.

## You need

- The newest verified export (`*.flynnosx`) and its recorded sha256, from the Mac's backup folder (or ARCADE's last 14, if the box is up).
- A shell on ARCADE with sudo (Claude's admin account, F-031), or the scratch machine for a drill.
- The `flynnosd` binary at the version that wrote the export or newer (old exports are upgraded on read).

## Steps

1. **Pick the file and check it.** On the Mac:
   `shasum -a 256 <file>` and compare with the recorded value. A mismatch means do not use this file; take the next older one.
2. **Stop the service** so nothing writes: `sudo systemctl stop flynnosd`.
3. **Set the damaged data dir aside** (do not delete it yet): move `/var/lib/flynnos` to a dated folder. Leave an empty data dir.
4. **Copy the file to ARCADE** over the normal keys-only SSH.
5. **Import with the digest:**
   `sudo flynnosd import <file> --sha256 <the recorded hex>`
   Import refuses unless the archive digest matches, verifies every file's checksum, then replays the hash chain. It reports success only when all of that passes. Any failure means stop and try an older file; the data dir stays empty.
6. **Start the service:** `sudo flynnosd install` (first time or after a re-install) or `sudo systemctl start flynnosd`. Check `flynnosd status`.
7. **Re-create what a backup never holds:**
   - set the remote-access PIN again (`flynnosd grants set-pin`) and re-approve clients if remote MCP is on;
   - re-add device credentials (`flynnosd secrets add ...`);
   - make a new card key (`flynnosd sextant keygen`), move the imported `checkpoints` folder out of the data dir (keep it), and restart the service: the old checkpoints were signed by a key the backup does not hold, and until this is done `flynnosd verify` fails and the nightly `flynnosd export` writes nothing;
   - re-apply config from the last good generation (`flynnos rollback N` or `flynnos apply`; `docs/design/config.md`).
8. **Check:** `get @system` and `brief` through MCP answer; a known ticket (for example the newest one in the export's day) exists; if you know the ledger head at backup time, it matches. PORTAL reconnects by itself.
9. **Forget the forgotten files again.** An export older than a forget brings the file's bytes back, and its history does not know it was forgotten. Take the newest ledger that can still be read (the old data dir, else the newest export imported into a scratch data dir) and run `flynnosd --data-dir <that dir> verify`: each `forgotten: sha256:...` line names one file. For each one the restored box does not list in its own `verify`, Flynn forgets it again from the Portal (only he can). Then delete the scratch dir.
10. **Keep the old data dir** for a week, then remove it with Flynn's okay (it may hold writes newer than the backup; compare before discarding).

## What is lost

Writes made after the export was taken (up to a day with the nightly job). If the old data dir is readable, tell Claude: the missing tail can be replayed from it by hand.

## Drill

Same steps on a scratch machine or a scratch data dir (`--data-dir`), a throwaway port and no `install`; compare head and ticket count with the live box; delete the scratch dir. Record the date and result in a Sea ticket.

## Later

When the Cloudflare copy exists, step 1 gets a first branch: fetch the encrypted copy, decrypt it with Flynn's key, then continue. When the Knowledge Store is on USB sticks, a second runbook covers it.
