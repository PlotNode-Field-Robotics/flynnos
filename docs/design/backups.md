# FlynnOS backups

Status: **decided (F-039), the first stage is the arrangement below.** The nightly job and the Mac pull are small scripts on ARCADE and on the Mac; they are not code in this repository, so this page is the description they follow, and `docs/runbooks/restore-sea/SKILL.md` is how to use a backup. Later stages (Cloudflare, USB sticks) are not built. Flynn's words: everything-app `docs/source/2026-12-05-bootstrap-1.md` (2026-12-06 16:43 and 17:19).

## What is backed up

The ledger: the Sea of Possibilities tickets, assets, links, comments, attachments' records and everything else FlynnOS keeps, as one `flynnosx` export (`flynnosd export`). The export carries a checksum per file and one for the whole stream, and `flynnosd import` verifies both and replays the DISC hash chain before it reports success. The hash chain alone shows a changed record, not a history cut short or written again from the start. So `flynnosd export` also compares the history with the signed checkpoints beside it (every checkpoint, by the card key) and writes nothing if they disagree or are missing. A good export therefore means the history agrees with what the card key signed.

**What that does not prove.** Newer checkpoints are noticed only through the `checkpoint` copy beside them. Without any key, someone with file access can delete the newest `.ckpt`, copy an older one over `checkpoint` and cut the history to match, and both `verify` and `export` pass. The two-day rule only catches records left without a checkpoint, not records cut away. Someone who has the card key, or who deletes both the key and the checkpoints, gets through too. Closing this needs an outside witness: a head kept where that person cannot reach (FT-203).

**When the checkpoints are the damaged part.** `flynnosd export --despite-checkpoint-failure` still makes a rescue copy: it prints every checkpoint problem and warns that the archive is not vouched for. The history must still replay. It is for a person at the keyboard; the nightly job never passes it.

**Never in a backup (F-039 #5):** the `auth/` folder (remote grants and the PIN hash, #162) and the secrets store `<data>/secrets/` (0700, never exported, `docs/design/remote-mcp.md`, `docs/design/devices.md` §9). After a restore, the PIN is set again and device credentials are added again; nothing secret rides in a backup file. Config is separate: generations in the config state dir (`docs/design/config.md`); `flynnos.toml` names secrets but never holds one.

## Forgotten files (F-103, FT-1554)

Backups **do** hold the bytes of stored files. A file Flynn forgets is deleted from the live box, but the exports made before the forget still hold it: ARCADE keeps the last 14, and how long the Mac keeps its copies is set on the Mac, not in this repository. The preview cache is not exported. After restoring an export older than a forget, forget those files again (`docs/runbooks/restore-sea/SKILL.md`). An export that runs while a file is being forgotten either holds a consistent copy or fails and is run again.

## Stage 1: ARCADE nightly, then the Mac pulls (now)

1. **03:17 Phoenix time on ARCADE** (systemd `sea-backup.timer`, `Persistent=true`): `/usr/local/sbin/sea-backup` stops `flynnosd` for a few seconds, runs `flynnosd export` (which replays the whole hash chain and compares it with the signed checkpoints before writing), restarts the service, and only if the export succeeded installs it as `sea-YYYY-MM-DD.flynnosx` with a `.sha256` file beside it. A failed export installs nothing, so the previous good files stay. The last **14** exports are kept; the result is logged to the journal as `sea-backup`.
2. **04:17 on the Mac** (launchd agent): the Mac pulls the whole backup folder from ARCADE over SSH with rsync into `~/FlynnOS/backups/sea` and checks every file against the `.sha256` that ARCADE wrote when it made the file. Any mismatch stops the run and is logged as `BAD <file>`.
3. Two copies exist after each night: ARCADE's 14 and the Mac's.
4. **Missed nights are visible:** PORTAL's Home shows the age of the newest backup. It and `brief` warn when that backup is older than 36 hours, when there is none, and when the folder cannot be read (#212, FT-2013). `flynnosd` runs as its own user, so `/var/backups/flynnos` must let the `flynnos` group list it.

## Later stages (not built)

- **Cloudflare.** An **encrypted** copy goes to Flynn's Cloudflare account (the one that serves the external MCP). Needs its own design page before it is built (key handling, retention, how a restore finds the key).
- **Knowledge Store on USB.** Flynn wants the Knowledge Store compressed onto two 128 GB sticks: one stays plugged into ARCADE, the other is swapped in for each backup and kept disconnected in a drawer afterwards. Large files (ROMs, big photo sets) may outgrow a stick; moving heavy files to a NAS and linking them from the article is a later option (F-034 #5). Design comes with the Knowledge Store design, which Flynn wants to discuss first.

## Restore drill

A backup nobody has restored is a guess. Once a quarter, and after any change to the export format, Claude runs the drill in `docs/runbooks/restore-sea/SKILL.md` on a scratch data dir (never the live one): import the newest Mac copy with its `--sha256`, start a throwaway service on it, compare the ledger head and the ticket count with the live box, then delete the scratch dir. The result goes in a Sea ticket.

## Related

`docs/runbooks/restore-sea/SKILL.md` (the restore steps), `docs/design/config.md` (config is restored from generations, not from this), F-028 and `docs/proofs/chain-tamper.md` (why a changed ledger has a different head).
