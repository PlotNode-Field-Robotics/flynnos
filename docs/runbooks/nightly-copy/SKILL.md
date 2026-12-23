---
name: nightly-copy
description: Install the flynnos-copy nightly timer on ARCADE for the first time, rotate its key, or roll it back. Use when setting up, rotating or removing the nightly copy of FlynnOS records to the private design repo.
metadata:
  flynnos-catalogue: runbook
---
# Runbook: install the nightly copy on ARCADE

Use this to install `flynnos-copy` and its systemd timer on ARCADE for the first time, to rotate its key, and to roll it back. The copy writes FlynnOS's records out as files and pushes one commit a night to the private design repo (`PlotNode-Field-Robotics/everything-app`). It never writes FlynnOS itself, never force-pushes, and its only credentials are one deploy key (that one repo) and two local door keys.

**Rules:** the private key never leaves ARCADE and is never printed, logged, copied into a chat, a ticket or a repo; the install log shows only its fingerprint. The nightly timer ships **disabled**; you turn it on only after a clean manual `verify` (steps 11 and 12). Every file the sandboxed copy reads for trust (its ssh config and both known_hosts files) is **root-owned**, so a compromised copy cannot edit what it trusts. Do every step by hand on ARCADE or over the normal keys-only SSH. Replace each `<placeholder>`; none of the real values goes in this file.

## You need

- A shell on ARCADE with sudo (the admin account), and `gh` logged in with admin on `PlotNode-Field-Robotics/everything-app` (on ARCADE or on another machine; only the public half of the key crosses over).
- The `flynnos-copy` binary installed by `scripts/arcade-update.sh` (it is in the ARCADE tarball): `/usr/local/bin/flynnos-copy`. Check: `flynnos-copy check-config --parse-only` prints `"ok":true`.
- A checkout of the public repo at the installed build's commit (for the unit files and the egress script), here called `<checkout>`.
- `curl`, `jq`, `openssh-client`, `/usr/bin/git`, systemd (with cgroup BPF; step 2 proves it).
- The service account that runs `flynnosd` (called `flynnos` below) and its data dir (`/var/lib/flynnos`).
- The number of the standing Sea ticket that gets a comment when a run fails (`<FT-n>`).

## Steps

1. **Create the user.** No login, no shell, home is its state dir:
   `sudo useradd --system --home-dir /var/lib/flynnos-copy --no-create-home --shell /usr/sbin/nologin flynnos-copy`
2. **Prove the network limit works. Stop here if it does not.** The unit's whole network rule (`IPAddressDeny=any`) depends on the kernel's cgroup BPF filtering; without it systemd accepts the setting and enforces nothing. This must **fail** (exit non-zero, no web page):
   ```
   if sudo systemd-run --wait --collect -q -p User=flynnos-copy -p IPAddressDeny=any -p IPAddressAllow=localhost \
        curl -sS -m5 -o /dev/null https://example.com; then
     echo "STOP: the network limit is not enforced on this kernel"; false
   else echo "ok: blocked as expected"; fi
   ```
   If it prints `STOP`, do not install the unit: tell Claude (the fix is a kernel or systemd change, not a unit change).
3. **Create the state, clone and trust dirs.** The state dir and clone dir are the user's (0700); the clone dir must exist (empty) before the unit starts, because the unit mounts it. `.ssh` holds what the copy trusts, so it is **root-owned**. The importer's read-only copy of the public repo lives outside the state dir:
   ```
   sudo install -d -m 0700 -o flynnos-copy -g flynnos-copy /var/lib/flynnos-copy /var/lib/flynnos-copy/keys /var/lib/flynnos-copy/reports /var/lib/flynnos-copy/everything-app
   sudo install -d -m 0755 -o root -g root /var/lib/flynnos-copy/.ssh
   sudo install -d -m 0755 -o flynnos-copy -g flynnos-copy /var/lib/flynnos-copy-public
   ```
   The keys dir is deliberately outside the FlynnOS data dir, so `flynnosd export` and backups never hold a key.
4. **Make the deploy key, on ARCADE.** `-q` and `-N ''` keep ssh-keygen quiet; then print only the fingerprint:
   `sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos nightly copy' -f /var/lib/flynnos-copy/keys/everything-app`
   `sudo -u flynnos-copy ssh-keygen -lf /var/lib/flynnos-copy/keys/everything-app.pub`
   Write the fingerprint (`SHA256:...`) in the install log. Never `cat` the file without `.pub`.
5. **Add the public half to the private repo as a write deploy key.** A deploy key opens exactly one repo; no account token is made. Only the `.pub` (public) moves. Get it to the machine where `gh` runs:
   - `gh` on ARCADE: `pub=$(mktemp) && sudo cat /var/lib/flynnos-copy/keys/everything-app.pub > "$pub"`
   - `gh` on another machine: `pub=$(mktemp) && ssh <admin>@<arcade> 'sudo cat /var/lib/flynnos-copy/keys/everything-app.pub' > "$pub"`

   Then:
   ```
   gh api -X POST repos/PlotNode-Field-Robotics/everything-app/keys \
     -f title='flynnos nightly copy (ARCADE)' -F key=@"$pub" -F read_only=false --jq '{id, read_only}'
   rm -f "$pub"
   ```
   Check it says `read_only: false`. Record the key `id` in the install log (rotation and rollback need it).
6. **Pin GitHub's host key** from the meta API, into the root-owned `.ssh` dir, and check it against GitHub's published fingerprint. The file holds only GitHub's ed25519 key:
   ```
   curl --proto '=https' --tlsv1.2 -fsSL https://api.github.com/meta \
     | jq -r '.ssh_keys[] | select(startswith("ssh-ed25519 ")) | "github.com " + .' \
     | sudo tee /var/lib/flynnos-copy/.ssh/known_hosts_github > /dev/null
   sudo chown root:root /var/lib/flynnos-copy/.ssh/known_hosts_github && sudo chmod 0644 /var/lib/flynnos-copy/.ssh/known_hosts_github
   ssh-keygen -lf /var/lib/flynnos-copy/.ssh/known_hosts_github
   ```
   The file must have exactly one line, and the fingerprint must be exactly
   `SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU` (GitHub's published ed25519 fingerprint; compare it with GitHub's documentation page "GitHub's SSH key fingerprints", a second source). `flynnos-copy check-config` repeats this comparison and fails on a mismatch, so a changed or tampered pin is caught on every check. If GitHub ever rotates its key, update the constant in `crates/flynnos-copy/src/check.rs` in a reviewed change first.
7. **Make the door keys and aliases.** A door is `ssh` to this machine's own sshd, locked to one forced command. There are two, each its own agent:
   - the **read door**, agent `copy`, `--read-only true`: the copy reads the chain through it (and the importer dry run, step 13);
   - the **notify door**, agent `copy-notify`, writable: used only to comment on the Sea ticket when a run fails. It is **not** an import agent and must never be added to the import agents (`import_agents` in the records config; today the list in `flynnos-records` is `copy`, `importer`): `copy-notify` is never trusted for owner words.

   ```
   sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos-copy door copy' -f /var/lib/flynnos-copy/keys/door-copy
   sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos-copy door copy-notify' -f /var/lib/flynnos-copy/keys/door-notify
   ```
   Add two lines to the `flynnos` account's `~/.ssh/authorized_keys` (one line each; `restrict` and `from` pin the key to a local forced command with no shell):
   ```
   restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent copy --read-only true" <door-copy.pub contents>
   restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent copy-notify --read-only false --allow-tools brief,comment" <door-notify.pub contents>
   ```
   The notify door is a narrow door (`--allow-tools`, GEM `flynnos-mcp --allow-tools`): it can orient and comment, nothing else, so a leaked notify key cannot edit, close or link anything.
   A third key, agent `importer`, is only for the real import. Do not make it now; when the owner approves the real import, make it, add it with `--read-only false` the same way, use it once, and remove its line again.

   Pin this machine's own host key for the doors (root-owned, like everything the copy trusts):
   `ssh-keyscan -t ed25519 127.0.0.1 | sudo tee /var/lib/flynnos-copy/.ssh/known_hosts > /dev/null`, then compare `ssh-keygen -lf /var/lib/flynnos-copy/.ssh/known_hosts` with `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. Then write `/var/lib/flynnos-copy/.ssh/config`:
   ```
   Host flynnos-copy-ro
     HostName 127.0.0.1
     User flynnos
     IdentityFile /var/lib/flynnos-copy/keys/door-copy
   Host flynnos-copy-notify
     HostName 127.0.0.1
     User flynnos
     IdentityFile /var/lib/flynnos-copy/keys/door-notify
   Host *
     IdentitiesOnly yes
     BatchMode yes
     RequestTTY no
     StrictHostKeyChecking yes
     UserKnownHostsFile /var/lib/flynnos-copy/.ssh/known_hosts
   ```
   Make all three files root-owned and not writable by anyone else:
   `sudo chown root:root /var/lib/flynnos-copy/.ssh/config /var/lib/flynnos-copy/.ssh/known_hosts && sudo chmod 0644 /var/lib/flynnos-copy/.ssh/config /var/lib/flynnos-copy/.ssh/known_hosts`
   (`known_hosts_github` was done in step 6.)
8. **Add the settings** to `/etc/flynnos/flynnos.toml` (the unit passes `--machine arcade`), then `flynnos check`:
   ```toml
   [machine.arcade.copy]
   mode = "write"
   door_write = "flynnos-copy-notify"
   deploy_key_path = "/var/lib/flynnos-copy/keys/everything-app"
   known_hosts_path = "/var/lib/flynnos-copy/.ssh/known_hosts_github"
   sea_ticket = "<FT-n>"
   ```
   Every other key has the right default (state dir `/var/lib/flynnos-copy`, clone `/var/lib/flynnos-copy/everything-app`, remote the private repo over ssh, branch `main`). Then check the machine:
   `sudo -u flynnos-copy flynnos-copy check-config --config /etc/flynnos/flynnos.toml --machine arcade`
   It prints codes only and exits 0 when the key (0600, not a link), the pinned known_hosts (the one GitHub ed25519 key, with the fingerprint from step 6), the state dir and `/usr/bin/git` are all in place. Any code points back at a step: `no_deploy_key`/`deploy_key_missing`/`deploy_key_mode` (step 4), `no_known_hosts`/`known_hosts_missing`/`known_hosts_writable`/`known_hosts_fingerprint` (step 6), `state_dir_missing` (step 3), `remote_not_github`, `git_missing`.
9. **Install the units, the egress script and its weekly refresh.** The unit blocks every address but localhost; GitHub's ranges change, so a root job refreshes them. The script is root-owned and lives outside anything the copy can write:
   ```
   sudo install -m 0644 <checkout>/scripts/flynnos-copy.service <checkout>/scripts/flynnos-copy.timer \
     <checkout>/scripts/flynnos-copy-egress.service <checkout>/scripts/flynnos-copy-egress.timer /etc/systemd/system/
   sudo install -m 0755 -o root -g root <checkout>/scripts/flynnos-copy-egress.sh /usr/local/sbin/flynnos-copy-egress
   sudo apt install jq        # if it is missing
   ```
   **DNS:** with a loopback stub resolver (`grep nameserver /etc/resolv.conf` shows `127.0.0.x`, as with systemd-resolved) no DNS entry is needed. Otherwise write the resolver you trust, one address per line, root-owned (the script refuses a file anyone else can write, and never reads `resolv.conf`, because a DHCP server could put any host there):
   `printf '<resolver address>\n' | sudo tee /etc/flynnos/copy-egress.dns > /dev/null && sudo chown root:root /etc/flynnos/copy-egress.dns && sudo chmod 0644 /etc/flynnos/copy-egress.dns`

   Run it once and read what it allowed (it prints every DNS address added and the number of GitHub ranges, and refuses private, loopback, huge or non-public ranges), then turn on the weekly refresh (this does **not** start the nightly copy):
   ```
   sudo /usr/local/sbin/flynnos-copy-egress
   sudo systemd-analyze verify flynnos-copy.service flynnos-copy.timer flynnos-copy-egress.service flynnos-copy-egress.timer
   sudo systemctl enable --now flynnos-copy-egress.timer
   ```
   If a refresh is ever missed and GitHub moved, the run fails closed with a network error and the failure comment says so; nothing is pushed.
10. **Protect `main` of the private repo** so a bug or a stolen key cannot rewrite or delete history (the copy never needs to). If the plan allows rulesets on private repos:
    ```
    gh api -X POST repos/PlotNode-Field-Robotics/everything-app/rulesets --input - <<'JSON'
    {"name":"no force-push or delete on main","target":"branch","enforcement":"active",
     "conditions":{"ref_name":{"include":["~DEFAULT_BRANCH"],"exclude":[]}},
     "rules":[{"type":"deletion"},{"type":"non_fast_forward"}],"bypass_actors":[]}
    JSON
    ```
    A plain fast-forward push (what the copy does) is unaffected. If GitHub answers that rulesets need a paid plan for this repo, skip it and note in the install log that the off-box backup of the repo is what covers a rewritten history; do not weaken anything else.
11. **First manual run, as a plain `verify`** (compares, writes nothing, but does clone the repo into the clone dir the first time). This proves the deploy key, the pin and both doors:
    ```
    sudo -u flynnos-copy /usr/local/bin/flynnos-copy verify --config /etc/flynnos/flynnos.toml --machine arcade \
      --report-dir /var/lib/flynnos-copy/reports -- /usr/bin/ssh flynnos-copy-ro
    echo "exit $?"
    ```
    Exit **0** means every owned file matches. Exit **3** means a content diff: the report in `/var/lib/flynnos-copy/reports/` shows the unified diff (read it on ARCADE; it holds real content, so it never goes in a ticket or a chat). Other exits: 1 failed, 2 usage or config, 4 a hand edit was left alone, 5 push refused, 6 a record behind a file is not live, 7 a read came back short or refused, 75 another run holds the lock. Stdout is a counts-only JSON summary.
12. **Run it again under the real sandbox**, still in verify mode, using a temporary drop-in that is gone at reboot:
    ```
    sudo install -d /run/systemd/system/flynnos-copy.service.d
    printf '[Service]\nExecStart=\nExecStart=/usr/local/bin/flynnos-copy verify --config /etc/flynnos/flynnos.toml --machine arcade --report-dir /var/lib/flynnos-copy/reports -- /usr/bin/ssh flynnos-copy-ro\n' \
      | sudo tee /run/systemd/system/flynnos-copy.service.d/verify-only.conf > /dev/null
    sudo systemctl daemon-reload && sudo systemctl start flynnos-copy.service; systemctl status flynnos-copy.service --no-pager
    sudo journalctl --namespace=flynnos -u flynnos-copy.service -n 30 --no-pager
    sudo rm /run/systemd/system/flynnos-copy.service.d/verify-only.conf && sudo systemctl daemon-reload
    ```
    It must end the same as step 11. If it is killed with `SIGSYS`, the sandbox's system call filter stopped something: tell Claude (do not loosen the unit by hand). If ssh says it cannot connect, the egress drop-in or the DNS entry is missing (step 9).
13. **Importer dry run** (only while the importer is still in use, before the switch). It reads the design checkout and the public repo, sends no writes, writes a report and prints counts. It runs over the **read-only `copy` door**: the dry run only calls `brief`, `find` and `plan`, and `plan` is a read on the server (a read-only connection may call it; the real import is the only thing that needs a writable door and the `importer` key). It takes the same lock as the nightly run, so it cannot overlap one:
    ```
    sudo -u flynnos-copy git clone --no-tags https://github.com/PlotNode-Field-Robotics/flynnos.git /var/lib/flynnos-copy-public/flynnos
    sudo -u flynnos-copy /usr/local/bin/flynnos-copy import --dry-run --design /var/lib/flynnos-copy/everything-app \
      --public /var/lib/flynnos-copy-public/flynnos --report-dir /var/lib/flynnos-copy/reports \
      --config /etc/flynnos/flynnos.toml --machine arcade -- /usr/bin/ssh flynnos-copy-ro
    ```
    Exit 0 means nothing blocks the import; 3 means blockers (the report lists them; nothing was applied). If the server's plan check ever refuses the dry run over the read door (an error naming the door, not a blocker), make the `importer` key for this one run only (step 7), then remove it. A real import is a separate, reviewed step: do not drop `--dry-run` from this runbook.
14. **Turn the nightly timer on** only after steps 11 and 12 are clean:
    `sudo systemctl enable --now flynnos-copy.timer`
    Check: `systemctl list-timers flynnos-copy.timer --no-pager` shows the next run (04:07 local plus up to 20 minutes). After the first night: `systemctl status flynnos-copy.service`, `sudo cat /var/lib/flynnos-copy/last.json` (status, marker and counts only), and the new `nightly copy: m:<marker>, <n> files` commit on the private repo. A failed run leaves the unit failed and a comment on `<FT-n>`; the Portal's home screen then says a service has failed.
    A missing settings file, deploy key or known_hosts file now FAILS the unit (it shows as a failed service); systemd no longer skips the run.
    Age of the last good copy: `sudo -u flynnos-copy flynnos-copy check --config /etc/flynnos/flynnos.toml --machine arcade` exits 1 when there is none, it is older than 36 hours (`--max-age-h`), or the latest write run failed. No unit runs this yet, so a timer that is disabled or never fires raises nothing by itself: run it when in doubt.

## Normal failures

- **Exit 4 (hand edit):** someone edited an owned file in the repo by hand. That file was skipped, the rest went. Claude brings the edit into FlynnOS (`flynnos-copy import --path <owned path>`), so the next night writes it back.
- **Exit 5:** the push was refused after every retry (the repo kept moving). Run again later.
- **Exit 75:** another copy or importer run holds the lock. Nothing to do.
- **Exit 3 in write mode:** the render did not match the chain; nothing was pushed. Run step 11 and read the report.
- **Network error to GitHub:** run `sudo /usr/local/sbin/flynnos-copy-egress`, then try again.

## Rotate the deploy key

Use it when the key is lost, suspected, or on a schedule. Nothing needs restoring: a new key is just made. Order matters: the old key is removed from GitHub **before** the new one is made, so there is never a moment when a suspect key still opens the repo.
1. Stop the nightly run: `sudo systemctl disable --now flynnos-copy.timer`.
2. Move the old key aside (kept only until step 5): `sudo -u flynnos-copy sh -c 'cd /var/lib/flynnos-copy/keys && mv everything-app everything-app.old && mv everything-app.pub everything-app.pub.old'`.
3. Delete the old key on GitHub: `gh api -X DELETE repos/PlotNode-Field-Robotics/everything-app/keys/<old id>` (the id recorded in step 5; if it was lost: `gh api repos/PlotNode-Field-Robotics/everything-app/keys --jq '.[] | {id, title, created_at}'`).
4. Make the new key and add it (steps 4 and 5, including how the `.pub` gets to the machine with `gh`). **Record the new id** in the install log in place of the old one.
5. Delete the old private key: `sudo rm /var/lib/flynnos-copy/keys/everything-app.old /var/lib/flynnos-copy/keys/everything-app.pub.old`.
6. Run `check-config` (step 8) and a plain `verify` (step 11), then `sudo systemctl enable --now flynnos-copy.timer`.

## Rollback

- **Stop the nightly run:** `sudo systemctl disable --now flynnos-copy.timer flynnos-copy-egress.timer`. This alone is enough to undo "on".
- **Take the access away:** delete the deploy key on GitHub (`gh api -X DELETE repos/PlotNode-Field-Robotics/everything-app/keys/<id from step 5>`); remove the `--agent copy` and `--agent copy-notify` lines (and any `--agent importer` line) from the `flynnos` account's `authorized_keys`; delete the ruleset from step 10 only if you are removing the copy for good (it protects history either way).
- **Remove it from the machine:** `sudo rm /etc/systemd/system/flynnos-copy.service /etc/systemd/system/flynnos-copy.timer /etc/systemd/system/flynnos-copy-egress.service /etc/systemd/system/flynnos-copy-egress.timer /usr/local/sbin/flynnos-copy-egress /etc/flynnos/copy-egress.dns && sudo rm -r /etc/systemd/system/flynnos-copy.service.d && sudo systemctl daemon-reload`; remove `[machine.arcade.copy]` from `flynnos.toml`; then `sudo userdel flynnos-copy` and `sudo rm -r /var/lib/flynnos-copy /var/lib/flynnos-copy-public` (they hold the clone, the keys and the state; nothing in them is the only copy of anything).
- **A bad commit already pushed:** it is a normal commit on `main` of the private repo. Revert it with a new commit (`git revert`); never rewrite history or force-push. The next run writes the correct files.
- **A bad binary:** `scripts/arcade-update.sh` keeps the previous one as `/usr/local/bin/flynnos-copy.prev`; copy it back and run step 11.
