# Runbook: install the nightly copy on ARCADE

Use this to install `flynnos-copy` and its systemd timer on ARCADE for the first time, and to roll it back. The copy writes FlynnOS's records out as files and pushes one commit a night to the private design repo (`PlotNode-Field-Robotics/everything-app`). It never writes FlynnOS itself, never force-pushes, and its only credentials are one deploy key (that one repo) and two local door keys.

**Rules:** the private key never leaves ARCADE and is never printed, logged, copied into a chat, a ticket or a repo; the install log shows only its fingerprint. The timer ships **disabled**; you turn it on only after a clean manual `verify` (steps 9 and 10). Do every step by hand on ARCADE or over the normal keys-only SSH. Replace each `<placeholder>`; none of the real values goes in this file.

## You need

- A shell on ARCADE with sudo (the admin account) and `gh` logged in with admin on `PlotNode-Field-Robotics/everything-app` (on ARCADE or on another machine; only the public half of the key crosses over).
- The `flynnos-copy` binary installed by `scripts/arcade-update.sh` (it is in the ARCADE tarball): `/usr/local/bin/flynnos-copy`. Check: `flynnos-copy check-config --parse-only` prints `"ok":true`.
- `curl`, `jq`, `openssh-client`, `/usr/bin/git`, systemd.
- The service account that runs `flynnosd` (called `flynnos` below) and its data dir (`/var/lib/flynnos`).
- The number of the standing Sea ticket that gets a comment when a run fails (`<FT-n>`).

## Steps

1. **Create the user.** No login, no shell, home is its state dir:
   `sudo useradd --system --home-dir /var/lib/flynnos-copy --no-create-home --shell /usr/sbin/nologin flynnos-copy`
2. **Create the state and clone dirs** (all 0700, owned by the new user). The clone dir must exist (empty) before the unit starts, because the unit mounts it:
   `sudo install -d -m 0700 -o flynnos-copy -g flynnos-copy /var/lib/flynnos-copy /var/lib/flynnos-copy/keys /var/lib/flynnos-copy/.ssh /var/lib/flynnos-copy/reports /var/lib/flynnos-copy/everything-app`
   The keys dir is deliberately outside the FlynnOS data dir, so `flynnosd export` and backups never hold a key.
3. **Make the deploy key, on ARCADE.** `-q` and `-N ''` keep ssh-keygen from printing anything but a fingerprint check afterwards:
   `sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos nightly copy' -f /var/lib/flynnos-copy/keys/everything-app`
   `sudo -u flynnos-copy ssh-keygen -lf /var/lib/flynnos-copy/keys/everything-app.pub`
   Write the fingerprint (`SHA256:...`) in the install log. Never `cat` the file without `.pub`.
4. **Add the public half to the private repo as a write deploy key.** A deploy key opens exactly one repo; no account token is made. Copy only the `.pub` out (it is public) and delete the copy:
   ```
   pub=$(mktemp) && sudo cat /var/lib/flynnos-copy/keys/everything-app.pub > "$pub"
   gh api -X POST repos/PlotNode-Field-Robotics/everything-app/keys \
     -f title='flynnos nightly copy (ARCADE)' -F key=@"$pub" -F read_only=false --jq '{id, read_only}'
   rm -f "$pub"
   ```
   Check it says `read_only: false`. Note the key `id` (needed for rollback).
5. **Pin GitHub's host key** from the meta API into the keys dir, and check it. The file holds only GitHub's ed25519 key:
   ```
   sudo -u flynnos-copy sh -c "curl --proto '=https' --tlsv1.2 -fsSL https://api.github.com/meta \
     | jq -r '.ssh_keys[] | select(startswith(\"ssh-ed25519 \")) | \"github.com \" + .' \
     > /var/lib/flynnos-copy/keys/known_hosts"
   sudo chmod 0644 /var/lib/flynnos-copy/keys/known_hosts
   sudo -u flynnos-copy ssh-keygen -lf /var/lib/flynnos-copy/keys/known_hosts
   curl -fsS https://api.github.com/meta | jq -r '.ssh_key_fingerprints.SHA256_ED25519'
   ```
   The two fingerprints must be the same, and the file must have exactly one line. Also compare the fingerprint with the one in GitHub's documentation (a second, separate source) before going on.
6. **Make the two door keys and the door aliases.** A door is `ssh` to this machine's own sshd, locked to one forced command. The read door (agent `copy`, read only) is for the copy; the write door (agent `importer`) is used only for the failure comment and the importer:
   ```
   sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos-copy door copy' -f /var/lib/flynnos-copy/keys/door-copy
   sudo -u flynnos-copy ssh-keygen -q -t ed25519 -N '' -C 'flynnos-copy door importer' -f /var/lib/flynnos-copy/keys/door-importer
   ```
   Add two lines to the `flynnos` account's `~/.ssh/authorized_keys` (one line each, `restrict` and `from` pin the key to a local forced command with no shell):
   ```
   restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent copy --read-only true" <door-copy.pub contents>
   restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /var/lib/flynnos/disc.seg --agent importer --read-only false" <door-importer.pub contents>
   ```
   Pin this machine's own host key for the doors, as the new user:
   `sudo -u flynnos-copy sh -c 'ssh-keyscan -t ed25519 127.0.0.1 > /var/lib/flynnos-copy/.ssh/known_hosts'` and compare `ssh-keygen -lf /var/lib/flynnos-copy/.ssh/known_hosts` with `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`. Then write `/var/lib/flynnos-copy/.ssh/config` (owner `flynnos-copy`, 0600):
   ```
   Host flynnos-copy-ro
     HostName 127.0.0.1
     User flynnos
     IdentityFile /var/lib/flynnos-copy/keys/door-copy
   Host flynnos-copy-rw
     HostName 127.0.0.1
     User flynnos
     IdentityFile /var/lib/flynnos-copy/keys/door-importer
   Host *
     IdentitiesOnly yes
     BatchMode yes
     RequestTTY no
     StrictHostKeyChecking yes
     UserKnownHostsFile /var/lib/flynnos-copy/.ssh/known_hosts
   ```
   The alias names are the defaults of `[copy] door_read` and `door_write`.
7. **Add the settings** to `/etc/flynnos/flynnos.toml` (the unit passes `--machine arcade`), then `flynnos check`:
   ```toml
   [machine.arcade.copy]
   mode = "write"
   deploy_key_path = "/var/lib/flynnos-copy/keys/everything-app"
   known_hosts_path = "/var/lib/flynnos-copy/keys/known_hosts"
   sea_ticket = "<FT-n>"
   ```
   Every other key has the right default (state dir `/var/lib/flynnos-copy`, clone `/var/lib/flynnos-copy/everything-app`, remote the private repo over ssh, branch `main`). Then check the machine:
   `sudo -u flynnos-copy flynnos-copy check-config --config /etc/flynnos/flynnos.toml --machine arcade`
   It prints codes only and exits 0 when the key (0600, not a link), the pinned known_hosts, the state dir and `/usr/bin/git` are all in place. Any code is a step above that was missed: `no_deploy_key`/`deploy_key_missing`/`deploy_key_mode` (steps 3-4), `no_known_hosts`/`known_hosts_missing`/`known_hosts_writable` (step 5), `state_dir_missing` (step 2), `remote_not_github`, `git_missing`.
8. **Install the unit and timer** (the timer is not enabled), and give the unit GitHub egress. The unit blocks every address but localhost; GitHub's ranges change, so they are not in the file. The script writes a drop-in from GitHub's meta API plus this machine's DNS servers:
   ```
   sudo install -m 0644 scripts/flynnos-copy.service scripts/flynnos-copy.timer /etc/systemd/system/
   sudo apt install jq        # if it is missing
   sudo scripts/flynnos-copy-egress.sh
   sudo systemd-analyze verify flynnos-copy.service flynnos-copy.timer
   ```
   Keep the ranges fresh: run `sudo scripts/flynnos-copy-egress.sh` weekly (a root cron line or timer; it only writes when something changed). If it is ever late and GitHub moved, the run fails closed with a network error and the failure comment says so; nothing is pushed. (An operator may instead write `IPAddressAllow=` by hand in their own drop-in.)
9. **First manual run, as a plain `verify`** (compares, writes nothing, but does clone the repo into the clone dir the first time). This proves the deploy key, the pin and both doors:
   ```
   sudo -u flynnos-copy /usr/local/bin/flynnos-copy verify --config /etc/flynnos/flynnos.toml --machine arcade \
     --report-dir /var/lib/flynnos-copy/reports -- /usr/bin/ssh flynnos-copy-ro
   echo "exit $?"
   ```
   Exit **0** means every owned file matches. Exit **3** means a content diff: the report in `/var/lib/flynnos-copy/reports/` shows the unified diff (read it on ARCADE; it holds real content, so it never goes in a ticket or a chat). Other exits: 1 failed, 2 usage or config, 4 a hand edit was left alone, 5 push refused, 6 a record behind a file is not live, 7 a read came back short or refused, 75 another run holds the lock. Stdout is a counts-only JSON summary.
10. **Run it again under the real sandbox** with the unit's own limits, still in verify mode, using a temporary drop-in that is gone at reboot:
    ```
    sudo install -d /run/systemd/system/flynnos-copy.service.d
    printf '[Service]\nExecStart=\nExecStart=/usr/local/bin/flynnos-copy verify --config /etc/flynnos/flynnos.toml --machine arcade --report-dir /var/lib/flynnos-copy/reports -- /usr/bin/ssh flynnos-copy-ro\n' \
      | sudo tee /run/systemd/system/flynnos-copy.service.d/verify-only.conf > /dev/null
    sudo systemctl daemon-reload && sudo systemctl start flynnos-copy.service; systemctl status flynnos-copy.service --no-pager
    sudo journalctl -u flynnos-copy.service -n 30 --no-pager
    sudo rm -r /run/systemd/system/flynnos-copy.service.d/verify-only.conf && sudo systemctl daemon-reload
    ```
    It must end the same as step 9. If it is killed with `SIGSYS`, the sandbox's system call filter stopped something: tell Claude (do not loosen the unit by hand). If ssh says it cannot connect, the egress drop-in or the DNS server is missing (step 8).
11. **Importer dry run** (only while the importer is still in use, before the switch). It reads the design checkout and the public repo and sends no writes; it writes a report and prints counts. It takes the same lock, so it cannot overlap a nightly run:
    ```
    sudo -u flynnos-copy git clone --no-tags https://github.com/PlotNode-Field-Robotics/flynnos.git /var/lib/flynnos-copy/flynnos-public
    sudo -u flynnos-copy /usr/local/bin/flynnos-copy import --dry-run --design /var/lib/flynnos-copy/everything-app \
      --public /var/lib/flynnos-copy/flynnos-public --report-dir /var/lib/flynnos-copy/reports \
      --config /etc/flynnos/flynnos.toml --machine arcade -- /usr/bin/ssh flynnos-copy-rw
    ```
    Exit 0 means nothing blocks the import; 3 means blockers (the report lists them; nothing was applied). A real import is a separate, reviewed step: do not drop `--dry-run` from this runbook.
12. **Turn the timer on** only after steps 9 and 10 are clean:
    `sudo systemctl enable --now flynnos-copy.timer`
    Check: `systemctl list-timers flynnos-copy.timer --no-pager` shows the next run (03:17 local plus up to 20 minutes). After the first night: `systemctl status flynnos-copy.service`, `sudo cat /var/lib/flynnos-copy/last.json` (status, marker and counts only), and the new `nightly copy: m:<marker>, <n> files` commit on the private repo. A failed run leaves the unit failed and a comment on `<FT-n>`.

## Normal failures

- **Exit 4 (hand edit):** someone edited an owned file in the repo by hand. That file was skipped, the rest went. Claude brings the edit into FlynnOS (`flynnos-copy import --path <owned path>`), so the next night writes it back.
- **Exit 5:** the push was refused after every retry (the repo kept moving). Run again later.
- **Exit 75:** another copy or importer run holds the lock. Nothing to do.
- **Exit 3 in write mode:** the render did not match the chain; nothing was pushed. Run step 9 and read the report.

## Rollback

- **Stop the nightly run:** `sudo systemctl disable --now flynnos-copy.timer`. This alone is enough to undo "on".
- **Take the access away:** delete the deploy key on GitHub (`gh api -X DELETE repos/PlotNode-Field-Robotics/everything-app/keys/<id from step 4>`); remove the two `--agent copy` and `--agent importer` lines from the `flynnos` account's `authorized_keys`. A lost or suspect private key is handled the same way: delete it on GitHub, make a new one (steps 3-4); nothing needs restoring.
- **Remove it from the machine:** `sudo rm /etc/systemd/system/flynnos-copy.service /etc/systemd/system/flynnos-copy.timer && sudo rm -r /etc/systemd/system/flynnos-copy.service.d && sudo systemctl daemon-reload`; remove `[machine.arcade.copy]` from `flynnos.toml`; then `sudo userdel flynnos-copy` and `sudo rm -r /var/lib/flynnos-copy` (it holds the clone, the keys and the state; nothing in it is the only copy of anything).
- **A bad commit already pushed:** it is a normal commit on `main` of the private repo. Revert it with a new commit (`git revert`); never rewrite history or force-push. The next run writes the correct files.
- **A bad binary:** `scripts/arcade-update.sh` keeps the previous one as `/usr/local/bin/flynnos-copy.prev`; copy it back and run step 9.
