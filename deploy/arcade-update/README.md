# ARCADE updates itself

`flynnos-update.timer` runs `flynnos-update.service` every minute (up to 15 seconds late, so the download is not on the minute). The service runs `scripts/arcade-update.sh` in its unattended mode (`AUTO=1`): when `main` has a new signed build in the `arcade-latest` release, ARCADE installs it, checks it, and rolls back by itself if it does not work.

## What one run does

1. Takes the update lock, so a run by hand and the timer never overlap.
2. Downloads only `SHA256SUMS` (a few bytes). If that build is the one installed, or one on the failed list, it stops there and writes nothing.
3. Checks that what runs now is healthy: `flynnosd` is active, `flynnosd status` answers (the local `/health`), the running process is the installed file, and the Portal answers through Caddy at `PORTAL_URL` with the web build `current` names. If not, it writes a `WARNING ... NOT HEALTHY` line and installs the newer build anyway, because a fix can only arrive that way. If the new build is not healthy either, exactly the files from before go back, the build is listed as `unhealthy-box:`, and every run fails (exit 1, so the unit shows as failed) until a newer build comes or the box is healthy again; then that build gets one more try, so a problem that was already there is not blamed on it for good. A `flynnosd` that is stopped (`systemctl stop`, as in the restore runbook) is never started: nothing changes, and every run fails with a `STOPPED` line while a new build or a cut-off update waits.
4. Downloads the tarball and checks the checksum **and** the build attestation (signed by `arcade-build.yml` on `main`). The attestation is always required in this mode. A build is listed only when the attestation was read and does not match; if it could not be checked (GitHub or Sigstore down, not there yet), nothing is installed or listed and the next run tries again.
5. Runs the usual install, with every guard the script has: tarball path checks, the pinned libpdfium, the new binaries run before anything is replaced, no downgrade, `.prev` copies, the web build in its own folder with the `current` and `previous` links.
6. Restarts `flynnosd` and checks it locally (systemd, `flynnosd status`, the running file) and then through Caddy: `PORTAL_URL/api/v1/health`, `PORTAL_URL/api/v1/build` (the daemon's version and the web build it serves) and `PORTAL_URL/build.json` (the web build Caddy serves). It also checks that the side units that ran before (`flynnos-periscope`, `flynnos-resolver`, `flynnos-preview`) still run, and checks MCP as agents use it: the new `flynnos-mcp`, run as `flynnos` in a transient unit (`systemd-run`), does a hello, the tool list and one read. The MCP check is required only when it worked just before the update; otherwise the build is installed and the journal line says `MCP NOT checked`. A build that passes every other check but fails the MCP or side-unit one is rolled back and listed `soft-fail:`; later runs try it again, 3 tries in all (the journal line says `try N of 3`), then it is refused like any rolled back build. MCP is not checked after a rollback and never makes a build `unhealthy-box:`. Any failure puts the previous binaries, libpdfium and web build back. If the Portal does not answer after the rollback either, it broke during the update: the build is listed as `unhealthy-box:` and tried again once the box is healthy. A build that hangs at its start is rolled back too: a restart may take `RESTART_TIMEOUT` seconds, 180 by default. To change it, add a line `RESTART_TIMEOUT=<seconds>` to `/etc/flynnos/arcade-update.env`; keep it well under the unit's 10 minute limit. `flynnosd` took 3 to 4 seconds to start on ARCADE in December 2026 (nine restarts), so the default is about 45 times that. The start replays the whole history, so it grows slowly. A store that is read-only (health says `read_only`, `flynnosd status` exits 4) is not healthy: the new build is rolled back and listed, so it is not installed over and over, and the journal says the store is read-only. Rolling back does not free a full disk: if the previous build is read-only too, the box is at fault, so the new build is listed as `unhealthy-box:` (not `rolled back:`) and a person has to free space and restart `flynnosd`. A box that was already read-only before the update gets the newer build once, as for any unhealthy box. While the store is read-only every run fails and says `READ-ONLY`.
   After the new build is proven healthy, a last cosmetic step makes `/usr/local/bin/gem`, a link to `flynnos`, so `gem bug` is `flynnos gem bug` (the manual in the terminal, FT-710). It never hides another `gem` (RubyGems in `/usr/bin` or anywhere on the PATH), never replaces another program, takes its own link away again if a real `gem` appears later, and a failure in it only prints a note: the update goes on and nothing is rolled back for it.
7. Writes one line to the journal: `installed`, `skip`, `refused` or `rolled back`.

**A rollback and the ledger.** A build does not start on a ledger that holds a record it cannot read (a new record kind, payload version or event), so if the new build wrote one, the previous build stays down after a rollback and the run says `CANNOT READ newer records`. The updater never restores or cuts the ledger, and takes no copy of it before an update: go forward to a build that reads it.

**Files installed by hand.** A person copies the updater and the units onto the box. The build carries its own copies in `host/` (`arcade-update.sh`, the `.service` and `.timer` files of this folder, `Caddyfile.template`), and an install run writes one more journal line for each installed updater or unit that differs: `installed <path> differs from build <sha>: install it by hand`. It is a report only: nothing is installed or restarted and the run does not fail. The Caddyfile is not compared, because the live one is the template edited by hand: check a template change yourself (`deploy/caddy/README.md`).

**If a run is cut off.** While files are being replaced, `/usr/local/share/flynnos/arcade-pending` says what is going in and how to undo it. An error or a stop signal undoes the update at once. After a power cut or a hard kill the next run finds that file first: it keeps the new build if every file is in place and healthy, otherwise it puts the old files back, fails (exit 1), and the build gets one more try (`interrupted:` on the failed list; the second time it stays there). If a step of a rollback fails, the other steps still run and the next run does it again.

A build that was refused or rolled back goes on the failed list (`/usr/local/share/flynnos/arcade-failed`) and is never tried again by itself; the next build from `main` is. The timer stays off from 03:00 to 04:00 (sea-backup stops `flynnosd` at 03:17; the custody check runs from 03:30), and the script skips 03:10-04:00 and any time `sea-backup.service` is running.

Why it runs as root: the update writes `/usr/local/bin` and restarts `flynnosd`, so a sudo rule that allows that is root anyway, and a password-less one would hand it to everything that runs as `flynn`. As root the script uses no sudo, and systemd keeps it in a box: the system is read-only except the four folders an update writes, with no new privileges and only the capabilities a file install needs. A run by hand still goes as `flynn` with sudo, as before; the script refuses to run as root without `AUTO=1`.

## Install (once)

### Flynn: the GitHub token

`gh attestation verify` needs a GitHub token even for this public repository. Claude never sees it.

1. On GitHub: Settings, Developer settings, Personal access tokens, **Fine-grained tokens**, Generate new token.
2. Name it for ARCADE's updates, give it an expiry, Resource owner: your account, Repository access: **Public repositories (read-only)**. Add **no permissions** at all.
3. On ARCADE, put it in a root-only file (paste the token at the prompt, then Enter, then Ctrl-D):

   ```sh
   sudo install -d -m 0700 -o root -g root /etc/flynnos/secrets
   sudo sh -c 'umask 077; cat > /etc/flynnos/secrets/gh-token'
   sudo chmod 0600 /etc/flynnos/secrets/gh-token
   ```

   When the token expires, a run that finds a new build fails with a `failed:` line in the journal (the build is not listed, so it installs once the token works again); make a new one the same way.

### The rest (Claude or Flynn, on ARCADE, from a checkout of `main`)

```sh
# needs gh and flock (util-linux); gh is in Raspberry Pi OS trixie
sudo apt install gh
# the script, root-owned (it is not in the release tarball: copy it again when it changes)
sudo install -m 0755 -o root -g root scripts/arcade-update.sh /usr/local/sbin/flynnos-arcade-update
# the four folders the unit may write must exist
sudo install -d -m 0755 -o root -g root /usr/local/lib/flynnos /usr/local/share/flynnos /srv/flynnos-portal
# where the Portal is, through Caddy (the first name in [portal] hosts)
echo 'PORTAL_URL=https://<portal host>' | sudo tee /etc/flynnos/arcade-update.env > /dev/null
sudo chmod 0644 /etc/flynnos/arcade-update.env
# the units
sudo install -m 0644 deploy/arcade-update/flynnos-update.service deploy/arcade-update/flynnos-update.timer /etc/systemd/system/
sudo systemctl daemon-reload
# one run now, outside 03:10-04:00, and read what it did
sudo systemctl start flynnos-update.service
sudo journalctl --namespace=flynnos -u flynnos-update -n 5 --no-pager
sudo cat /usr/local/share/flynnos/arcade-update.log
# then turn the timer on
sudo systemctl enable --now flynnos-update.timer
systemctl list-timers flynnos-update.timer
```

If the build on `arcade-latest` is the one installed, the first run writes nothing (that is a pass). To see a full run, wait for the next merge to `main` and its `arcade-build` run.

## Day to day

- What it did: `sudo journalctl --namespace=flynnos -u flynnos-update`. The full output of the last run that wrote a line is in `/usr/local/share/flynnos/arcade-update.log`.
- Stop it: `sudo systemctl disable --now flynnos-update.timer`.
- Try a listed build again: delete its line from `/usr/local/share/flynnos/arcade-failed`, or run `FORCE=1 scripts/arcade-update.sh` by hand as `flynn`.
- A run by hand (`scripts/arcade-update.sh` as `flynn`) waits for nobody: if the timer's run holds the lock it says so and stops.

## Network errors

A download retries inside the run (3 tries with backoff, 60 seconds at most). If the network is still down (DNS, connect, TLS, timeout, HTTP 5xx or 429), an unattended run writes `network unreachable ..., will try next timer run` and exits 0, so the unit does not fail. The count of runs in a row is kept in `/usr/local/share/flynnos/arcade-netfail`; at 30 in a row (`NET_FAIL_MAX`, about half an hour at one run a minute) the run fails, so you hear about a network that stays down. The count resets when a run gets its tarball, or finds nothing new to install. Install, checksum, attestation and rollback failures still fail the unit at once.

## The TV app (FT-773)

A merged TV app (`apps/firetv`) does not reach the TVs by itself unless this step is on. `flynnos-tv-update.service` runs `scripts/arcade-tv-update.sh` as `claude` (the user that keeps the TV keys and the signing key); `scripts/arcade-update.sh` starts it after every install, and `flynnos-tv-update.timer` repeats it every 30 minutes, because the TV build (`firetv` workflow) and the ARCADE build finish at different times. A run:

1. fetches the newest successful `firetv` run on `main` (the `flynnos-tv-unsigned` artifact: the unsigned APK and `version.txt`, its Android versionCode), runs `gh attestation verify` on both (build provenance from `firetv.yml` on `main`; a run with no attestation is refused and nothing is signed), and signs it with the keystore the config names (the same key as every earlier build, so `install -r` keeps each TV's pairing);
2. for each TV in the TV list: `adb connect`, reads `versionName` from `dumpsys package`, and only when the build is newer runs `install -r`, starts the listener (it stays stopped after an install until it is started), checks the new `versionName` and that the listener's port answers;
3. refuses a TV list name or host that starts with `-` or has a character outside `A-Za-z0-9._:-`, never installs on a TV that is already newer than the build, and skips a TV that does not answer without failing; a TV that fails is named, and the others go on;
4. writes one line (reached, updated, skipped, failed, with the TV names) to the journal and to `~claude/.flynnos-tv/tv-update.log`.

There is no FlynnOS ticket hook in a shell script, so the result is in the journal and the log only.

Secrets: none are new. The unit reads only existing files, by path: the update's GitHub token `/etc/flynnos/secrets/gh-token` (systemd hands it over as a credential), and the keystore `/home/claude/tv-trial/sign.p12` with its password file `/home/claude/tv-trial/sign.pass`, the ones every earlier TV build was signed with; plus `~claude/.android` (adb's key the TVs already trust) and the TV list. Claude never reads the key, password or token.

Setup (once, on ARCADE; adb is not installed there yet: `sudo apt install adb`; `~claude/.android` must exist):

```sh
sudo install -m 0755 -o root -g root scripts/arcade-tv-update.sh /usr/local/sbin/flynnos-arcade-tv-update
# /etc/flynnos/tv-update.env names files only:
#   TV_LIST_FILE=/home/claude/.flynnos-tv/tvs        lines: name host[:adb port]
#   TV_KEYSTORE=/home/claude/tv-trial/sign.p12
#   TV_KEYSTORE_PASS=/home/claude/tv-trial/sign.pass
#   TV_KEY_ALIAS=<alias, if the keystore has several>
#   PATH=<a PATH that has adb and apksigner>
sudo install -m 0644 deploy/arcade-update/flynnos-tv-update.service deploy/arcade-update/flynnos-tv-update.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start flynnos-tv-update.service
sudo journalctl --namespace=flynnos -u flynnos-tv-update -n 5 --no-pager
sudo systemctl enable --now flynnos-tv-update.timer
```

## The Forge digest (FT-1209, FT-1254)

The Kora Forge (`rafe-walker/kora-proving-ground`) runs rounds back to back (about 14 a day) with its `forge-round` workflow, and each round ends with a digest: the artifact `forge-digest` (`forge-digest.json`, schema v2, `forge-digest.md`, and `forge-daily.md`, the trends across the day's rounds). Each find carries `count` and `of` ("seen in 9 of 14 rounds"), `first_round` and `flaky`. `flynnos-forge-morning.service` runs `scripts/arcade-forge-morning.sh` (the names stay from the nightly version), and `flynnos-forge-morning.timer` starts it every hour at :07 (never in the 03:00 hour). A run:

1. downloads the artifact of the newest successful `forge-round` run with the update's existing GitHub token (systemd hands it over as the credential `gh-token`, like the TV updater);
2. validates the JSON before anything else. It is outside data: schema `v == 2`, every field's type, length caps (a key is 1 to 300 printable ASCII characters, a title 200, a detail 4000), at most 100 jobs, 100 finds and 500 open keys, a run id that is a number, a round id, a real date. One bad field refuses the whole file and nothing is written to FlynnOS;
3. stops quietly if that digest is already imported (`/var/lib/flynnos-forge/done-ROUNDID`) and no daily status update is due;
4. writes to FlynnOS through the existing local door, `flynnos-mcp ... --agent forge --allow-tools find,plan,apply --allow-ops create,comment --join`: the same stdio client every local agent uses, narrowed so it can only search, create and comment, never as the owner, with no new GitHub secret and no new key. It runs as `flynnos` because the door only joins a ledger service of the same user;
5. writes: ONE status update a day, "Forge daily LOCALDATE" (a short summary built by the script, at most 3900 characters: counts, up to 10 finds new since the last status update, "and N more (see the digest link)", the run link; the full detail stays in the digest; if it cannot be written the run logs a warning and still exits 0 when the tickets went in, and the next run tries again), made by the first run at or after 06:00 local time (`FORGE_DAILY_HOUR`), never one per round; a bug or task under FT-812 for each find whose key never had a ticket (category `flynnos.qa`, tags `forge-find` and `kora-forge`, priority normal, a body with a `forge-key: KEY` line, the "seen in X of Y rounds" line, why, and the run link). A key counts as having had a ticket if any `forge-find` ticket under FT-812, open or closed, carries its `forge-key:` line, or `/var/lib/flynnos-forge/filed_keys` lists it, so a key never makes a second ticket. A find seen in one round only is marked flaky in its ticket (tag `flaky`, and one comment if it turns flaky later), never closed; a comment "not seen on DATE" on the ticket of a key that dropped out of `open_keys`, which is the last 24 hours of rounds (never a close). A job that fails or times out in three rounds in a row arrives as a find of kind `job_failing`. Every write has a fixed idempotency key made from the round id and the key, so a rerun or a run that stopped half way never writes twice;
6. writes one result line to the journal and to `/var/lib/flynnos-forge/forge-morning.log`.

Secrets: none are new. The unit reads only `/etc/flynnos/secrets/gh-token`, as a credential. Claude never reads the token. The Forge repository is public, so a token with no permissions can download its artifacts.

Setup (once, on ARCADE; needs `gh`, `jq` and `flock`, which the other updaters already need, and a running `flynnosd`):

```sh
sudo install -m 0755 -o root -g root scripts/arcade-forge-morning.sh /usr/local/sbin/flynnos-forge-morning
# the door must exist, and /var/lib/flynnos/disc.seg is the ledger (set FLYNNOS_DATA in
# /etc/flynnos/forge-morning.env only if it is somewhere else; the file is optional)
test -x /usr/local/bin/flynnos-mcp
sudo install -m 0644 deploy/arcade-update/flynnos-forge-morning.service deploy/arcade-update/flynnos-forge-morning.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl start flynnos-forge-morning.service   # says 'no successful forge-round run yet' until the Forge chain has run
sudo journalctl --namespace=flynnos -u flynnos-forge-morning -n 5 --no-pager
sudo systemctl enable --now flynnos-forge-morning.timer
systemctl list-timers flynnos-forge-morning.timer
```

The first run after the Forge has produced a digest imports it at once. To try it again, delete `/var/lib/flynnos-forge/done-ROUNDID`: the status update and tickets are found by search and not made twice. Already installed (the nightly version)? Run the same `install` lines again, then `sudo systemctl daemon-reload && sudo systemctl restart flynnos-forge-morning.timer`: the timer becomes hourly. Stop it: `sudo systemctl disable --now flynnos-forge-morning.timer`.

## Tentacle auto-update (FT-1239)

`tentacle-fleet` keeps every device's Tentacle on the newest attested release. It ships in the ARCADE tarball (`/usr/local/bin/tentacle-fleet`, installed by the update above); `flynnos-tentacle-fleet.timer` runs it every 30 minutes. A run:

1. **Trust.** Takes the newest published `tentacle-vX.Y.Z` release and refuses it unless: the tag is resolved to one commit sha at the start and every check uses that sha (on `main`, `gh attestation verify --source-digest`, install.sh read at that commit), and the run is refused if the tag later points elsewhere; the tag's commit is on `main`; `SHA256SUMS` and both Linux tarballs pass `gh attestation verify` (signer `tentacle-release.yml`, source ref the tag); each tarball matches its `SHA256SUMS` line; and `dist/install.sh` inside the tarball is byte for byte the file in git at the tag (its sha256 is passed to the device and checked there). A refusal is a failed run with the reason in the journal; no device is touched.
2. **Fleet.** The device list comes from FlynnOS (`get @devices`, the ready SSH devices) and commands go through the same `device` tool as everyone else, over `flynnos-mcp --join` (a narrow door named `tentacle-fleet`). No new key, nothing stored on GitHub. Each device is probed: `uname -m` for the arch, and `/etc/NIXOS`, `rw`/`ro`, `ha` for its kind. A device whose fresh Kora heartbeat (no older than 150 s) already reports the release is current and is **not contacted at all** (FT-1612), unless something is open on it (a half-done install or app update, an old question, a per-device hold). The updater must also know what the device is from an earlier real look (`kind-<device>`; so each device is contacted once after this update), and for the Home Assistant app the version seen within a day must be the one paired with the release. An app behind its pair never reads current. A stale, missing or different heartbeat always leads to a real look.
3. **Canary.** ARCADE (`TENTACLE_FLEET_CANARY`) goes first; the rest wait until it is `active`, runs the new binary and Kora has a fresh heartbeat reporting that version (`get @kora/health`). Then the others, one at a time.
3b. **Planned work (FT-1367, FT-1435).** Just before the first step that changes a device (an install, a rollback, a NixOS switch, the Home Assistant app update or restore, a Mac install), and never for a probe or for a device that is current, off, held, halted or skipped, it writes a small file `<device>-<kind>.window` to its own `planned/` state folder (`/var/lib/tentacle-fleet/planned`, or `TENTACLE_FLEET_PLANNED`; the unit needs no new writable path): who, what, which device, which units, a start, and an end at most 30 minutes later (25 for these). Kora reads that folder and her own `planned/`, but only files that belong to her own user, in a folder only that user can write (so the fleet service must run as the same user as flynnosd), and quiets only the silence plan of that device until the end; a device still silent when it ends is planned as usual. When the work on that device is over, good or failed, the updater brings the end of its windows forward to three minutes from then (the restart's noise and the first heartbeats: false stalls came 1 to 2 minutes after a restart, and Kora calls a device silent after three missed 60 s heartbeats), and Kora stops holding a silence as soon as no window explains it. A run that dies first leaves a window that ends by itself after 25 minutes. Nothing is written in a `--dry-run`. The device's own events are kept quiet by the root-owned marker `/run/tentacle-planned` that the installer, the rollback, the NixOS module and the app leave on the device itself; the updater shortens it the same way when its work is over (not the app's on Home Assistant, which is inside the app's container and ends after ten minutes). **Our own updater failing** (FT-1356). The run exits 2 when it cannot start (state folder, lock, the door), 3 when a release's files were read and do not check out (a wrong checksum or `install.sh`, a tag that moved or is not on main), and 1 for any other refusal or a failed device. Kora reads this from what systemd writes about `flynnos-tentacle-fleet.service` (not from the updater, which may be unable to reach FlynnOS). One failed run is a quiet record: no restart plan, no incident, no ticket. **After 6 failed runs in a row** (about 3 hours) she raises one incident and would-be ticket, "the fleet updater keeps failing"; **exit 3 raises one on the first run**, "refused a release". Neither has a restart step or escalates. A run that ends well closes it and starts the count again, and the count is kept across a restart of flynnosd. A halted version makes every run fail, so it is told too. A refused attestation, a failed download, a missing `SHA256SUMS` line or an unreadable `install.sh` is exit 1, not 3, so it is told after 6 runs: `gh` does not say apart "not signed" from "could not ask". This holds for the Mac build too: the Linux devices are still updated in that run, the run line says `no verified Mac build`, and the run ends with exit 1 even when every Mac is held or there is none. Look at the journal (`--namespace=flynnos`) or `tentacle-fleet.log`.
4. **Health and rollback.** After each install: service active, `tentacle --version` is the release, and a Kora heartbeat from that version no older than 150 s and newer than the install. An install whose result was lost (the connection broke, or the job did not end by itself; FT-1596) is not a failure: the updater asks for the same job again while it runs, then waits on the device's install lock (`/tmp/tentacle-fleet-install.lock`) and judges by what the device really runs. If that cannot be known, the row is *waiting*, the record is kept and nothing is put back. A download that fails for a network reason with nothing changed (FT-1604) is *waiting* for that device only, with one ticket from the third run in a row (tried until it is filed); a download that cannot be written (disk full, curl 23) is *waiting* with a ticket saying so; an install that finds the lock taken is *waiting* (busy) and does nothing. A device or Kora that cannot be read after an install is *waiting*, never a rollback; checksum, hash and install failures still halt. Otherwise, if the install got as far as saving `tentacle.prev` (the install prints a marker) and that file is exactly the version that was running before, it is put back and the service restarted; an install that stopped earlier (download, checksum or hash refused) changed nothing and is not rolled back. A device that goes off in the middle of an install is recorded in `installing-<device>` in the state folder; at its next contact it is checked first (healthy: settled; otherwise the old one is put back, ticketed, the version halted), and no other device is updated while one is unsettled. A device that is **removed from the list** mid-install blocks nothing (FT-1599): its record is renamed to `parked-<device>`, one ticket names it, and it is checked if it is ever listed again. Then a ticket filed with the Tentacle's last journal lines, and the rollout of that version is **halted** (`/var/lib/tentacle-fleet/halted-X.Y.Z`; a newer release is tried by itself, delete the file to retry).

   **Macs (FT-1380).** A Mac is probed with its own commands (`crates/flynnos-mcp/src/fleet/mac.rs`): the program is `/usr/local/libexec/flynnos/tentacle` and the service is the launchd job `org.flynnos.tentacle`. The Mac build (`aarch64-apple-darwin`, from the same attested release) is checked on ARCADE like the Linux ones. On the Mac the files are copied into a root-owned 0700 folder, the checksum and the pinned `dist/macos/install.sh` hash are checked again there, and the release's own installer runs from there with `sudo -n` (a cut connection cannot stop it: SIGHUP is ignored, and the next step waits for it). The old program is kept as `tentacle.prev`. A failure is judged from the Mac's real state: if the old program is still running, nothing was switched and nothing is put back (no ticket, no halt, tried again next run); otherwise `tentacle.prev` is put back, the job is enabled and bootstrapped if it is not loaded, and "restored" is said only when the health check passes. **Standing Mac hold (FT-1446).** (How to hold one Mac or all of them, and release, is under *Holding Macs* below.) A file `hold-mac-<device id>` holds that one Mac in the same way (FT-1380; the run line says `<name>: held (hold-mac-<device id>): <reason>`). A file `hold-mac` in the state folder holds every Mac on every version; its text is the reason. While it exists no Mac is updated, and the run line says `Macs held: <reason>`. Linux devices are not affected, and a Mac install already begun is still settled. The updater never removes it: delete the file by hand to let the Macs update (the next run does). A per-version `halted-mac-X.Y.Z` still stops the Macs on that version only and a newer release is tried by itself. **One-time migration:** the first run after FT-1446 looks only at the newest `halted-mac-*` file (by version). If its text starts with `HOLD (FT-1380` (the hold text, never a failure's) the updater creates `hold-mac` from it. The hold is written first, then the marker; a run that finds `hold-mac` without the marker (a cut-off run) writes the marker. A `hold-mac` that exists in any form (empty, not text, unreadable, a folder) still holds, with a generic reason. Either way it then writes `hold-mac-migrated`, so this never happens again: a hold that was removed by hand cannot come back, and no failure file can ever turn into a hold. A dry run reports the hold but writes nothing. A Mac failure halts the Macs only (`halted-mac-X.Y.Z`); a Mac that could not be put back waits with a ticket and holds nobody up. The script's own refusals use exit codes 64 to 71, never curl's. Only `sudo -n` is used: if the updater's login needs a password for admin rights, nothing is changed and a ticket explains the one-time hand step. A Mac that is asleep or away is "waiting"; the install refuses to start on battery and holds the Mac awake for thirty minutes (`caffeinate`). A device whose Kora heartbeat (under six hours old) reports a version is never called "not installed": it is "needs a hand update".
5. **Devices that are off** are reported as waiting and retried at the next run. A device already on the release is only checked. **Behind devices (FT-1581).** Every device that had a Tentacle and is not on the newest release is listed in the run line and the status update with its version, how long, and why (`off`, `held`, `broken`, `behind`); since when is kept in `behind-<device>`. After 7 days (`TENTACLE_FLEET_BEHIND_DAYS`) one ticket is filed, at most one per device, kind (off, behind, broken) and release line (`0.3`); once the device is current again a later behind or broken spell gets its own ticket, while a device that is only off keeps one per line. A held device gets none, and an off device is described as off, not broken. A run that stops early (a halt, a half-done install) lists and tickets behind devices too, without contacting them, and writes a status update. A device that had a version and now shows none is *broken*, not "not installed".
6. **PiKVM.** The install runs in `rw` ... `ro`, with a trap that runs `ro` on every exit; so does the rollback.
7. **NixOS.** See `crates/tentacle/dist/nixos/README.md`: stop if `/etc/nixos` has uncommitted changes, write `tentacle-pin.json`, `nixos-rebuild build`, note the current system generation, `switch`, health check, then commit the pin. On a failure it `git checkout`s the pin and, **only if the switch made a new generation**, switches back to exactly the noted one (`nix-env --switch-generation`, then its `switch-to-configuration`; FT-1597). If the generation cannot be read it does not switch. The noted generation is kept in `installing-<device>` until the result is known: a laptop that sleeps, a switch still running or an unreadable Kora is *waiting*, with nothing rolled back, and is settled at a later run. Such a device holds up no other device (unless it is the canary); a release found bad on it still halts. Settling an older release halts only that one. A rebuild made by hand is never undone: the updater goes back only from the generation its own switch made, or while that release is the one installed, and otherwise files one ticket and leaves the machine alone. A switch that never landed is *waiting*, not a failed release; one still running on the third run is ticketed. **Before putting an older updater on the server**, remove any `installing-<device>` whose text says `nixos`: an older one would treat it as plain Linux.
8. **Home Assistant app** (FT-1317; Flynn 12-21: no Face ID step, back up first). For the Tentacle app only, after the canary has passed, the updater updates by itself; there is no question. In this order: `ha backups new --app <app> --name 'tentacle-fleet app update <from> to <to> <32 hex>'` (a partial backup of that one app), `ha backups info <slug>` to confirm it exists (exact name, type partial, holding exactly this app at the version it is on, no folders, no Home Assistant), then `ha addons update`, the options set again through the Supervisor (read and sent back in one command on the device, so their values never leave it; FT-1601; only a non-empty object is sent, and the run line says when the step was left out), `ha addons restart` (the app only) and a health check (app version, state started, fresh heartbeat). **Only the app version paired with the release is installed, and only once its image exists** (FT-1419): the pairing is `version:` in `addons/tentacle/config.yaml` at the release's commit. `ha apps update` has no version flag, so a store whose latest is not that version (newer: it is not installed; older: the pairing is not published yet) is *waiting*, and so is a store version whose image `ghcr.io/plotnode-field-robotics/<arch>-addon-tentacle:<version>` is not on the registry yet (the store lists a version as soon as the config changes on main, the image comes minutes later). Waiting writes no `ha-bad` file and does not halt; the next run asks again. The waiting line says when that cause was first seen and in which run it is (`ha-wait-<device>` in the state folder); when the same cause has repeated for six runs in a row (the same count as the unknown-health rule) one ticket is filed (fixed key per device and cause, so no second one). **No confirmed backup means no update**, a ticket, and a retry after a wait (the random part of the backup's name is kept per device and version in `ha-attempt-<device>-<version>`, the Supervisor is asked for a backup of that name before one is made, so one is never made twice; at most three tries, then a ticket and it gives up on that version). Before the update command a marker `ha-pending-<device>` is written (app, from, to, backup, stage); a run that was cut off is settled by the next one (healthy: done; failed: restore; cut off while restoring: restore again). This happens **even when the release is halted** (for instance another device failed meanwhile): a begun app update never waits for a person to clear a halt. Settling needs only what the marker recorded, not the release; nothing else is touched while the halt stands. **What settling does depends on the version the app shows now:** a version that is neither `from` nor `to` was put there by something else, so nothing is restored (a ticket says so and the marker is dropped); `from` is polled (a booting app is given time) and, when it is up, the update simply never took and is tried again with the same backup; `to` is health checked. **Before every restore** the app is looked at again (never restored over a version outside `from`/`to`, and not restored when it is already healthy on `from`) and `ha backups info` is read again and checked (the name equals the record, partial, one app, version `from`). A missing or stale Kora heartbeat while the Supervisor shows the new version started is *unknown*, never a failure: a working app is not rolled back because Kora lags. If no heartbeat existed before the update, the result says the Tentacle-version check after a restore was skipped. After six unknown runs one ticket is filed for that version and `ha-bad-<device>-<version>` is written, so the updater does not start the update again by itself until that file is deleted or a newer app version comes. A backup found by its name is reused only when its own date (from `ha backups info`) is no older than four hours by the clock and it holds the app at the version it is on; reusing it spends no try, but the tries are checked first (after three, it gives up). The update command itself is not started again at once when it never took: it waits an hour times the starts so far, and after three starts one ticket is filed and `ha-bad-<device>-<version>` is written. If a settled update failed while GitHub could not be asked, a `halt-pending` file in the state folder makes the next run that knows the release halt it before anything rolls out. A device or Kora that cannot be reached during the health check is *unknown*, not failed: nothing is restored and nothing marked bad; after six runs in a row a ticket is filed and the updater lets go. After a restore, Kora's heartbeat must show the Tentacle version it showed before the update. If the update or health fails: the app version is marked bad (`ha-bad-<device>-<version>` in the state folder, never tried again; a newer one is), this one app is restored with `ha backups restore <backup> --app <app> --homeassistant=false` (the Supervisor puts back the app version the backup holds, and its data and options; Home Assistant core is neither restored nor restarted), health is checked again, and a ticket says what happened. If the app never changed there is nothing to restore. If the restore also fails, the ticket says so in plain words and nothing more is tried. Lists are cut down with `jq` on the device and a cut answer is an error, never "no backup" (FT-1600). The updater only ever runs `ha addons ...` for that app, `ha store reload` and `ha backups ...`; it never touches Home Assistant core, the host, the OS or the Supervisor. **Clean-up:** it keeps the newest three backups it made on a device (recorded in `ha-backups-<device>` in the state folder: slug, time, exact name) and deletes an older one only when the record **and** the Supervisor agree: same slug, the exact name pattern, type partial, holding only this app. Any other backup is never touched. **Old questions:** an earlier version asked "HA Tentacle app X?"; an open one of those that this updater created is retired (closed as dropped, with a reason: the door allows `create,close`), never answered; an answered one or any other item is left alone.
9. **Record.** Per rollout one status update ("Tentacle X rollout: N done, M waiting, R rolled back"), written again only when those counts change, and one comment on each ticket named in the commits between the previous release and this one (once per version).

Secrets: none are new. The unit reads only `/etc/flynnos/secrets/gh-token` (a credential, never printed) and uses the ledger door that already exists. Claude never reads the token.

Setup (once, on ARCADE, after this build is installed by `flynnos-update`):

```sh
test -x /usr/local/bin/tentacle-fleet                # arrived with the ARCADE update
# optional settings; names only (canary, repo, health wait, behind days), no secret
sudo tee /etc/flynnos/tentacle-fleet.env > /dev/null <<'ENV'
TENTACLE_FLEET_CANARY=ARCADE
ENV
sudo install -m 0644 deploy/arcade-update/flynnos-tentacle-fleet.service deploy/arcade-update/flynnos-tentacle-fleet.timer /etc/systemd/system/
sudo systemctl daemon-reload
# look first: decides and prints, changes and writes nothing
sudo systemd-run --pipe --wait --uid=flynnos -p LoadCredential=gh-token:/etc/flynnos/secrets/gh-token -p StateDirectory=tentacle-fleet -E HOME=/var/lib/tentacle-fleet /usr/local/bin/tentacle-fleet --dry-run
# one real run, then the timer
sudo systemctl start flynnos-tentacle-fleet.service
sudo journalctl --namespace=flynnos -u flynnos-tentacle-fleet -n 5 --no-pager
sudo systemctl enable --now flynnos-tentacle-fleet.timer
systemctl list-timers flynnos-tentacle-fleet.timer
```

Day to day: what it did is `sudo journalctl --namespace=flynnos -u flynnos-tentacle-fleet` and `/var/lib/tentacle-fleet/tentacle-fleet.log`. Stop it: `sudo systemctl disable --now flynnos-tentacle-fleet.timer`.


### Holding Macs

A hold is a file in the updater's state folder; its text is the reason. It works for every version, a new release never passes it, and only a person removes it. Any entry of that name holds, even an empty or unreadable one. It takes effect at the next run (it does not stop a run already going). `<id>` is the device id from the FlynnOS device list, such as `DV-9`.

```sh
S=/var/lib/tentacle-fleet
# hold one Mac
echo 'why it is held' | sudo -u flynnos tee $S/hold-mac-<id> > /dev/null
# hold all Macs
echo 'why they are held' | sudo -u flynnos tee $S/hold-mac > /dev/null
# release one Mac, or all
sudo rm $S/hold-mac-<id>
sudo rm $S/hold-mac
```

**From "all held" to "only DV-9 held".** Do this only once ARCADE runs a release with per-Mac holds: an older updater ignores `hold-mac-DV-9`, and removing `hold-mac` would free DV-9. In this order:

1. create `hold-mac-DV-9`;
2. check it exists (`ls $S/hold-mac*`);
3. remove `hold-mac`;
4. after the next run, check that the run line shows `held (hold-mac-DV-9)` for that Mac.

The other Macs update at the next run. Removing `hold-mac` does not remove a per-Mac hold, and the other way round. A failure halt (`halted-mac-X.Y.Z`) is a different thing: it stops all Macs on that one version only.
