# tentacle

Kora's probe on each Linux device (FT-792). What it collects and how it runs is
in the crate table of the top-level `README.md`; the units and the example
config are in `dist/`.

## The device key

The Tentacle signs every batch with an ed25519 key that speaks for this one
device. Kora lists a new key as waiting until the owner accepts it by its
fingerprint.

- By default the key is `<state_dir>/device.key` (PKCS#8, mode 0600), made on
  first use. `tentacle pubkey` prints the public key and its fingerprint.
- A device whose root is read-only (the PiKVM) writes the key once at install
  instead, inside its read-write window:

  ```sh
  tentacle keygen --out /etc/tentacle/device.key
  ```

  It writes a new key with mode 0600, refuses to replace a file that is already
  there, and prints the public key and the 16-hex fingerprint (the same one
  `tentacle pubkey` prints). Make the `tentacle` user its owner
  (`chown tentacle:tentacle`), keep it 0600 or 0400, then set
  `key_file = "/etc/tentacle/device.key"` in the config.
- With `key_file` set the Tentacle only reads that file and never makes a key on
  its own. It refuses to start, with a clear error, if the file is missing, is
  a link or not a regular file, is not owned by the Tentacle's user or root, or
  has any mode other than 0600 or 0400. A re-flashed device therefore stops
  instead of quietly sending a new key that would sit waiting.

## Releases

Devices install the Tentacle only from a GitHub release, by exact version and
checksum. Nothing is built on the device.

- The workflow `.github/workflows/tentacle-release.yml` builds static musl
  binaries of `tentacle` and `tentacle-act` for `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`. One file runs on Debian, Ubuntu, Arch ARM and
  NixOS alike. The same workflow builds `tentacle` for Apple Silicon Macs
  (`aarch64-apple-darwin`) on a Linux runner with a pinned zig
  (cargo-zigbuild), without Apple's SDK.
- Each Linux build is checked: no ELF interpreter and no shared libraries,
  `tentacle --version` and `tentacle-act --version` match, and `tentacle check-config` passes on every
  example config in `dist/`.
- The Mac file cannot run on the builder. `.github/scripts/check-macho.py`
  checks that it is an arm64 Mach-O linking only the OS's own libraries, its
  minimum macOS version, its ad-hoc signature and its version; the Linux build
  of the same commit checks the Mac config. `dist/macos/install.sh` runs the
  file's `--version` and `check-config` on the Mac before installing it. No
  CI job runs the released Mac file: run it on a real Mac before each release.
  Mac tests are not in CI either (FT-1693): see the release steps below.
- A tag `tentacle-v<version>` (equal to this crate's version, on `main`) makes a
  release with one tarball per target, `SHA256SUMS` and a build provenance
  attestation. A release that already exists is never replaced: fix a release
  by tagging a new version.
- A manual run or a pull request only builds and keeps the files as a workflow
  artifact. A pull request that changes the workflow or the Mac check script
  builds all three targets; one that changes only the shipped crates,
  `Cargo.lock` or the toolchain builds the Mac file alone.

To cut a release:

1. Bump `version` in `Cargo.toml` through a normal PR.
2. On a Mac, in a clone that has the merged commit, run the Mac tests (tentacle,
   kora-core, kora) on it: `scripts/mac-tests.sh <merged commit> <work folder>`.
   It must end with `result:  ok`. The work folder keeps the build for next time.
3. Push the tag `tentacle-v<version>` on that commit.

Each tarball `tentacle-<version>-<target>.tar.gz` holds `tentacle`,
`tentacle-act` and the `dist/` folder (units and example config). The installer
never installs or enables `tentacle-act` on its own; one that is already
installed (binary, unit, socket) is updated with the rest.

**Updates are one step per file (FT-1575).** `install.sh` and the fleet
updater write a copy beside each file, sync it and `mv` it into place, units
first and the programs last, and keep what they replaced as `FILE.prev`. A
rollback puts the program and the units back and reloads systemd.

## Install from a release

Run this as a script (save it, then `bash install-tentacle.sh`), never as pasted
lines: with `set -euo pipefail` any failed check stops it before anything is
unpacked or installed. It needs `curl`, `sha256sum`, and `gh` signed in (the
attestation check is required). Set the version and the target first
(`x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`).

```sh
#!/usr/bin/env bash
set -euo pipefail
v=0.3.59
t=aarch64-unknown-linux-musl
repo=PlotNode-Field-Robotics/flynnos
f="tentacle-$v-$t.tar.gz"
base="https://github.com/$repo/releases/download/tentacle-v$v"

work=$(mktemp -d)
cd "$work"
curl -fsSLO "$base/$f"
curl -fsSLO "$base/SHA256SUMS"

# 1. Both files were built by this repo's release workflow, from the tag.
for x in "$f" SHA256SUMS; do
  gh attestation verify "$x" -R "$repo" \
    --signer-workflow "$repo/.github/workflows/tentacle-release.yml" \
    --source-ref "refs/tags/tentacle-v$v"
done

# 2. The tarball's own line is in SHA256SUMS, and it matches.
grep -E "^[0-9a-f]{64}  ${f//./\\.}\$" SHA256SUMS > one.sum
[ "$(wc -l < one.sum)" -eq 1 ]
sha256sum -c --strict one.sum

# 3. Only now unpack and install.
tar -xzf "$f"
cd "tentacle-$v-$t"
[ "$(./tentacle --version)" = "tentacle $v" ]
[ "$(./tentacle-act --version)" = "tentacle-act $v" ]
id tentacle > /dev/null 2>&1 \
  || sudo useradd --system --no-create-home --shell /usr/sbin/nologin tentacle
sudo install -m 0755 tentacle /usr/local/bin/tentacle
sudo install -m 0644 dist/tentacle.service /etc/systemd/system/tentacle.service
sudo install -d -m 0755 /etc/tentacle
if [ ! -e /etc/tentacle/tentacle.toml ]; then
  sudo install -m 0640 -g tentacle dist/tentacle.example.toml /etc/tentacle/tentacle.toml
fi
echo "Installed in /usr/local/bin. Edit /etc/tentacle/tentacle.toml, then run:"
echo "  sudo -u tentacle tentacle check-config --config /etc/tentacle/tentacle.toml"
```

An existing `/etc/tentacle/tentacle.toml` is kept. Enable the unit as the
rollout ticket for the device says (the unit's own header lists its groups).
`tentacle-act` is never installed by this script.

On NixOS, don't run this script: declare the user, the unit and the config in
a NixOS module in the system config instead, fetching the same release tarball
pinned by its `SHA256SUMS` hash (after the same attestation check).

The tag and `tentacle --version` must agree, and `tentacle-act --version` must
too, so bump both crates' `version` together.

## What the probe trusts, and its known limits (FT-1369, FT-1362, FT-1109)

**Who wrote a line.** `UNIT=`, `USER_UNIT=` and `CONTAINER_NAME=` are set by
the sender, so any local program can write them. The journal collector uses
them only when journald's own `_` fields (which a sender cannot set) show the
real writer: PID 1 (`_PID=1`, `_SYSTEMD_UNIT=init.scope`), a real user manager
(`_COMM=systemd`, `_SYSTEMD_UNIT=user@<uid>.service`,
`_SYSTEMD_USER_UNIT=init.scope`, `_UID=<uid>`), or the Docker daemon's
journald log driver (`_COMM=dockerd`, `_SYSTEMD_UNIT=docker.service`). Every
unit event carries `unit_scope`: `system`, or `user:<uid>` for a user's own
systemd manager; playbooks about units (a `unit` glob or the systemd source)
match system scope only.
**Tracebacks.** The Docker log driver logs every stderr line as an error, so a
container line with no level word of its own is judged by its wording, and a
Python traceback is judged by the line right before it (within 5 s): after a
`WARNING`, the `Traceback` header, the frames, a blank line and a chain line
("During handling of the above exception...") are lowered to warning, and the
exception line keeps its own level. A warning that logs a trace therefore
gives one Error, and a crash with no such line before it is all kept as it
was. Chained tracebacks stay together.

Known limits, with no code to change them: containers run by **podman**
(conmon), by **snap**'s docker, or by **rootless Docker** are not trusted, so
their lines keep no container name and stay ordinary journal lines of the
unit that wrote them; the sender-set `SYSLOG_IDENTIFIER` is still used by the
quiet rules, which only ever hide lines below warning that name no
failure, apart from the exact shapes under "What is quiet" below.

**Trends.** A disk or memory trend needs 24 hours of samples (100 or more in
the last day, one every 10 minutes), the value at 85% or more, and a steady
line. The history is saved in `pipeline.json`, so an update does not erase it:
after the first release with this, a device waits 24 hours once. A hole of 3
hours or more (a laptop that sleeps, a box that was off) starts the history
again, and the Tentacle says so once as an info event, so **a laptop that
sleeps rarely gets trend warnings**; that is the honest answer, not a fault.
At start the Tentacle logs a
sampling setting that can never reach the samples a trend needs.

**Conditions (report only).** Three things are said when they start, again
once a day while they last, and once when they end; Kora keeps one incident
open in between, and what is on is saved in `pipeline.json`. An incident that
goes without that daily word for 36 hours of the device's reporting time (not
while it is silent or in planned work) is closed as no longer reported. One
that comes back within a day of clearing is the same trouble: it is not
suggested again.

- A **disk** at or over `disk_warn_pct` (90) for two samples; over again once
  under that minus 3 for two samples, or when it is unmounted. A file system
  that is itself read-only is left out (except a PiKVM's image store); that
  the service sandbox mounts everything read-only does not count. On a Mac
  only the data volume is judged, not `/`, which shares its space.
- **Memory** with under 10% available for five samples; over once under 85%
  used for five. A Mac counts only `critical` memory pressure.
- A **systemd timer** that stopped firing, whether or not the timer unit is
  still running. It needs four intervals seen while the device stayed on (and
  eight days for a job more often than every two days), and is late after the
  larger of 1.5 usual and 1.25 longest intervals, plus an hour: a daily job
  after about 37 hours, a weekly one after about ten and a half days. Only
  time the device was watched without a 15-minute hole counts, so **a laptop
  that sleeps nightly gets no report**. Disabled, masked, removed and one-off
  timers are not reported. If
  `systemctl show` fails three times in a row, Kora holds a `timers_unread`
  incident until it works again (and closes no silent job meanwhile), and it
  is tried hourly.

Not covered: cron jobs, user-session timers, Macs and OpenRC; a job that had
already stopped before the Tentacle first saw it; calendar rhythms such as
"days 1 to 7 of a month"; `OnBootSec`-only timers; a disk going from 90% to
99% is not decided again; two disks sent under the same name share one
incident; static timers stopped on purpose by their service; a disk mounted
under `/root` or `/run/user`, which the service cannot see; a mergerfs pool
itself (its member disks are watched).

**What the service sees.** `/home` is mounted read-only, not hidden, so that
it can be measured. The Tentacle runs as its own user with no `CAP_DAC_*`, so
it can read there only what any account on the machine can. The mount checks
read the host's table (`/proc/1/mountinfo`) and take read-only from the file
system's own options, not from the sandbox's (`ro`, `emergency_ro`,
`shutdown`). Since Linux 6.12 ext4's `errors=remount-ro` sets none of these on
some kernels, so for an ext4 with recorded errors
(`/sys/fs/ext4/<dev>/errors_count`) and no flag, "read-only" and "writable"
are both left unanswered.

**ZFS (FT-1580).** One disk sample per pool, from `zpool list` (asked only
when something ZFS is mounted), at `/`, else the root dataset's mount point,
else the shortest one. It says the pool's fill, or the fill of the fullest
mounted dataset when that is more, and names that dataset (`fullest`); the
report stays about the pool's mount. A dataset over the limit, fuller than its
pool and clearly shorter of room than the pool's other datasets (a quota of its
own) gets its own sample and report instead. The ARC above its floor counts as available memory. If `zpool`
is missing or keeps failing, an event says so once and the figures are per
dataset (marked `zfs=per_dataset`), which cannot close a report that pool
figures had a part in.

**Limits of the service.** `dist/tentacle.service` allows 256 MB and no swap,
25% of a CPU and normal-lowest I/O priority. They were measured: the Tentacle
works with about 80 MB resident and its CPU comes in bursts; at 64 MB and 10%
it sat at its memory cap, in swap, and waited long enough that a `systemctl`
it started could pass its own time limit. The programs it starts count too:
`apt-get -s upgrade` alone took 108 MB on a media box, and at 112 MB it hung
for minutes and slowed every collector down (FT-1768). The PiKVM drop-in keeps its tighter
48 MB (with swap allowed there).

## When the device itself has trouble (FT-1577, FT-1578, FT-1582)

- **Full disk, or a spool that cannot be written.** Reading the logs pauses:
  what could not be spooled waits in memory (at most 512 items), the journal
  and unified-log positions stay where they are, and the spool is tried once a
  second. The log says so, the heartbeat names `spool` as failing (a stall
  after 10 minutes), and an event says how long it lasted. A restart in the
  meantime reads those lines again. The catch-up afterwards is still cut by
  each collector's per-minute budget: that is flood protection, and what is
  over it is dropped and counted. Events from other collectors that do
  not fit their queue meanwhile are dropped and counted. A batch is not sent
  while its id cannot be recorded in the spool, so Kora may hear nothing.
- **Positions** are saved only after the spool is synced to disk, at most 5 s
  behind, so a power cut repeats a few lines rather than passing any.
- **The queue** to the pipeline holds at most about 8 MB of events.
- **A damaged spool** loses the damaged lines only. The file as it was is
  kept for 30 days as `spool.jsonl.damaged`, and an event says so.
- **A collector or the push thread that panics** is started again, and an
  event says so.

## When Kora is away (FT-1376)

ARCADE's service restarts for every new build, and the proxy in front of it
answers 502 meanwhile. A Kora that cannot be reached, answers 502 or 504, or
answers 503 from the proxy or as `restarting`, is tried again at most 30 s
apart (spread, so devices do not arrive together), or after `Retry-After`.

The log says nothing until that has lasted 2 minutes, or tries have failed for
3 of the last 10 minutes; then a line at most every 10 minutes, and one when a
lasting outage ends. A refusal (400, 401, 403, 413 and the rest), a TLS
failure and Kora's own 503 (`store_unavailable`) are logged at once.

The spool keeps everything meanwhile, and a batch sent again keeps its id, so
Kora takes it once when she is stopped as a service. A kill or a power cut in
the middle can still take a batch again. Kora's own silence check (3 missed
heartbeats) is what finds a device that stays away.

## When Kora refuses a batch (FT-1570)

Every refusal backs off. What Kora refuses is kept and tried again later, not
lost (only the spool's own size cap, and a single item too large for Kora,
delete).

- **Clock.** If this device's clock is more than 24 hours from Kora's, the
  whole spool is kept and tried again (at most a minute apart). The log says
  so; set the clock (NTP) and it goes through.
- **A bad item.** The batch is halved until the item Kora refuses is alone.
  It is **parked**: it stays in the spool, out of the batches.
- **Holding a shape.** Items of one kind from one collector are a shape.
  When 5 of a shape have been parked with none delivered in between, the
  shape is held: its items stay in the spool, everything else is sent as
  usual, and one event says so.
- **Trying again.** Now and then (at most `max_backoff_s` apart, plus a
  quarter) one held or parked item per shape is sent on its own. Any one Kora
  takes lifts the hold; a parked one also unparks its whole shape. A restart
  keeps the marks.
- **A lost answer.** An item tried on its own goes under the same id every
  time, and one whose try found Kora away is tried again before any other of
  its shape, so that she takes it once. An item that never gets an answer
  does not hold up the rest: after three such tries with other pushes getting
  through in between (an outage does not count), it is parked and the next
  item has its turn. A batch that gets no answer three times in that way is
  halved until the item is found and parked, as a refused batch is; the log
  says once that it was parked. If Kora had taken what she did not answer for,
  it can count twice under the new id. Not covered: which one that was is
  forgotten over a restart of the Tentacle (another one getting through then
  sends it in a batch under a new id, and it can count twice), and so is one
  whose next try she answers with an error of her own.
- **No item answered at all.** After three items in a row were parked for
  getting no answer, it is Kora's path for items that fails: no more are split
  or parked, and the log says so once. Now and then the newest item is sent on
  its own. One sent so without an answer stays out of the batches, is sent
  once more under the same id, and then another has the turn (at most eight
  wait like that; a restart forgets which).
- **A hold ends** when none of its items is left in the spool.
- **What was held back comes late.** What the Tentacle says about a condition
  carries a number (`said_order`, kept in the state folder) by which Kora
  drops a message older than one she already took, whatever the clocks say.
  The number is at least the clock in milliseconds, so a restored state
  folder goes past what was said; if a slow clock prevents that, Kora follows
  the lower numbers from the second new message on and logs it once.
- **A full spool** drops parked items first among those of one severity.
- **Seeing it.** The heartbeat carries `parked` (items) and `held` (shapes);
  Kora's health view shows them. A refused retry is logged.

**Downgrading** to a version before 0.3.43: it reads the same spool and
ignores the marks, so it sends the parked items again. If Kora still refuses
them, it **deletes** the batch they are in, good items included, as older
versions always did on a 400.

**Older Tentacles** (before 0.3.43) also get the old answer from a new Kora,
a 400 for a wrong clock, and delete that batch.

## What is quiet, and why (FT-838, FT-1377, FT-1432)

Routine lines are matched by their exact shape: who wrote it and the fixed
text. A warning, an error and a line naming a failure pass, apart from the
fixed part of a shape listed here. **Counted** means one summary line per five
minutes with the number (and, on a Mac, the process names), so a change in
volume still shows.

| Where | Quiet | Still sent |
| --- | --- | --- |
| Linux | `sudo` session opened and closed for root | the `COMMAND=` line, refusals, other users |
| Linux | `systemd-user` and `cron` PAM sessions; `mpris-proxy` found and lost lines | the cron `CMD` line, their errors |
| Linux | a user manager's start-up and exit lines, its `session.slice` | the same text from PID 1 |
| Linux | "Consumed ... CPU time"; "Starting" of a `systemd-run` unit; "Deactivated successfully" of a scope, a `systemd-run` unit, a oneshot or a timer's job | the clean end of any other service (it may be the only record), sockets, timers, mounts, "Started" with the command, failures, the fleet updater |
| Mac, counted | `powerd` assertion lines; four repeating kernel lines; `sshd`'s resolver "send failed" | sleep, wake, shutdown cause, faults |
| Mac, counted | sandbox and System Policy denials of a few chatty Apple daemons, lookups, and reads of Apple's system paths | other processes, operations and paths |
| HA app, counted | audit `BPF` and netfilter additions; `dockerd` and `containerd` `level=info` | netfilter removals, `PROCTITLE`, other audit records, warnings and errors |

In the Home Assistant app Docker logs every container line at error. An
`Accepted` SSH login, a clean disconnect and `s6-rc: info:` are stored as
info. A failed login keeps its level.

## Waiting updates, a stuck dpkg, a drive tool that does not run

All report only: nothing is installed, restarted or repaired.

- The reports name the packages: security updates and the others apart, held
  or kept back ones, and what a waiting reboot is for. A list that changes
  from day to day stays one report; it is taken back when nothing waits.
- With automatic security updates on (apt: `unattended-upgrade`, its timer
  and `APT::Periodic::Unattended-Upgrade`; dnf: a `dnf-automatic` timer that
  applies), a security update is reported only after it has waited 36 hours of
  polls, counted by package name. A setting that cannot be read keeps its last
  answer (never read counts as off). An open report ends only when no security
  update waits.
- A failed check (`apt-get`, `dnf`, `checkupdates`) ends nothing: the open
  reports are said again daily as they last were. Failing on two polls in a
  row (6 hours apart by default, not reported as a stalled collector) is its
  own report, "this device can't check for updates", closed when a check
  works.
- What each manager can tell: apt names security, other and held packages and
  the reboot's packages (`/run/reboot-required.pkgs`); dnf names security and
  other updates and what `needs-restarting` lists, not holds; pacman names
  waiting and `[ignored]` packages but not which are security fixes; apk is
  not collected.
- On apt the reboot flag and `/var/lib/dpkg/updates` are looked at every three
  minutes. A dpkg run holding its lock is in progress; the file left with no
  lock for ten minutes is reported.
- `smartctl` that cannot start or cannot open a drive on two polls in a row is
  reported as that, not as a stalled collector.

**After a restart (FT-1393).** A unit already failed and macOS updates
waiting are told once, again when they change or after a day. What was told is
kept in the state folder (`systemd.failed`, `mac_system.waiting`); without it,
or with it damaged, they are told again. A unit that fails anew is always told
at once. A fact counts as told only once its line is in the spool: one lost on
the way is said again. The daily word on a unit still failed carries
`again=yes` and makes no new plan.

## PiKVM

The PiKVM runs the normal Tentacle with a PiKVM profile. Its root file system is
read-only (`/run`, `/var/log` and `/tmp` are tmpfs), so the profile changes only
where things live:

- `dist/pikvm/tentacle.service.d/pikvm.conf` is a drop-in for the normal unit.
  State and the spool move to tmpfs (`RuntimeDirectory=tentacle`, so
  `/run/tentacle`, kept across a restart and lost on reboot), and `MemoryMax`
  drops to 48M. The user, the one capability and the hardening are the normal
  unit's.
- `dist/pikvm/tentacle.pikvm.toml` is the example config: `state_dir =
  "/run/tentacle"`, a 4 MB spool, `key_file = "/etc/tentacle/device.key"`,
  SMART, Docker and packages off (no `smartctl`; the pacman sync list is stale
  on a read-only root).
- `dist/pikvm/sysusers.d/tentacle.conf` makes the `tentacle` user at boot if it
  is ever missing.
- The key is written once at install, inside the read-write window, and the
  Tentacle only reads it. A re-flashed PiKVM stops with a clear error instead
  of sending a new key.
- `[collectors.pi]` (FT-821 P4) reads the firmware's `get_throttled` word
  from `/sys` without root: under-voltage, a capped clock, throttling and the
  soft temperature limit, now and since boot. It reads that one file and
  nothing else (no kvmd, no power, GPIO or USB). Any Tentacle has it on; a box
  that is not a Pi finds no file and the collector stays idle. Kora's
  `pi_throttled` playbook records what it sends.

Install it with `dist/install.sh --pikvm`, run as root from a copy of the
`dist/` folder on the PiKVM:

```sh
sudo bash dist/install.sh --pikvm --config tentacle.toml --kora-pub kora.pub
```

It downloads the pinned release into a temp folder, requires the same checks as
above (`gh attestation verify --signer-workflow --source-ref
refs/tags/tentacle-v<version>` on the tarball and `SHA256SUMS`, `sha256sum -c
--strict` on exactly one line, and `tentacle --version` and `tentacle-act
--version` equal to the pinned version), and runs the new binary's
`check-config` on the new config and on an existing `/etc/tentacle/tentacle.toml`
(an upgrade keeps it). Only then does it run `rw`, install the
binary, the unit, the drop-in, the sysusers file, the config and Kora's public
key (an existing config or key file is kept), make the `tentacle` user if it is
missing, run `tentacle keygen --out /etc/tentacle/device.key` if there is no key
(then `chown tentacle:tentacle` and `chmod 0600`), and enable the unit. A trap
runs `ro` on every exit, error or not. It does not start the unit, never
installs `tentacle-act`, and never touches kvmd.

Accept the fingerprint `keygen` prints in Kora, then
`systemctl start tentacle`. To change anything in `/etc` later, run `rw` first
and `ro` after. The kept config is checked again with the installed binary
before `try-restart`. The script's pinned version equals this crate's version (a test
checks it), and the release needs `key_file` and `keygen` (FT-825), so install
from the first release cut after them.

### A device without gh

The PiKVM has no signed-in `gh`, so it cannot check the attestation itself.
Check it on a trusted machine that has `gh`, copy the checked files over, and
let the device check the checksum:

```sh
# On the trusted machine (needs curl, sha256sum and gh signed in):
bash dist/verify-release.sh --target aarch64-unknown-linux-musl
# It downloads the pinned release, runs gh attestation verify
# --signer-workflow --source-ref on both files and sha256sum -c --strict,
# then prints the scp line, for example:
scp /tmp/tmp.XXXX/tentacle-0.3.59-aarch64-unknown-linux-musl.tar.gz \
  /tmp/tmp.XXXX/SHA256SUMS root@DEVICE:/root/

# On the device, from a copy of the dist/ folder:
sudo bash dist/install.sh --pikvm --config tentacle.toml --kora-pub kora.pub \
  --tarball /root/tentacle-0.3.59-aarch64-unknown-linux-musl.tar.gz \
  --sums /root/SHA256SUMS --attested-elsewhere
```

`--tarball FILE --sums FILE` use those files instead of downloading. Both
paths must be absolute and the tarball's name must be
`tentacle-<pinned version>-<this machine's target>.tar.gz`. They skip the
attestation step, so the script refuses them without `--attested-elsewhere`,
and with it prints a warning that the caller must already have run
`gh attestation verify --signer-workflow ... --source-ref ...` on both files.
Everything else still runs on the device: the one-line `sha256sum -c --strict`
check, the version checks, `check-config`, `rw`/`ro` and `keygen`.
`verify-release.sh` pins the same version as `install.sh` (a test checks it).

### Kora playbooks and map

`dist/pikvm/map.toml` (FT-821 P5) is an example dependency map: kvmd-otg
feeds kvmd, which feeds nginx and janus, plus the MSD mount. Every node gives
its events the `pikvm` role. Kora reads it from its maps folder as `<device
id>.toml`. Two starter playbooks need that role:

- `kvmd_down`: a kvmd unit failed or is looping. Record only; Kora never
  restarts kvmd, since a kvmd-otg restart drops the target's USB devices.
- `msd_filling`: the MSD partition crossed the disk warning. Record only.

### What should be running (FT-1374)

On Linux the heartbeat carries a state report every two minutes: the active
services, sockets and timers, the one-shot services, the mount targets, the
containers (name, state and health, nothing else) and, when changed, the list
of installed unit files. Each part says what it is: read, unknown (no `items`:
it could not be read) or left out (this device has no such thing: the
collector is off). Nothing is ever turned from unknown into empty. A name the
scrubber would change is left out, and Kora does not call it missing. macOS
and the Home Assistant app send none.

Containers are read with `GET /containers/json?all=1` from the Docker
collector's own socket, once a minute, only when that collector is on. A
socket proxy has to allow that as well as `GET /events`, or containers stay
unknown.

### The Docker collector and its read-only proxy (FT-1391)

The `docker` group is as good as root, so the Tentacle is never in it.
`tentacle docker-proxy` is: a second service, under its own user
`docker-events-proxy`, listening on `/run/docker-events-proxy.sock` (root and
the `tentacle` group). It answers three requests and no others: `GET /events`,
`GET /containers/json?all=1` and `GET /containers/{name}/json`. It writes its
own requests to Docker (only the checked name comes from the caller) and
writes each answer anew:

| answer | what comes back |
|---|---|
| list | name, state, health mark |
| one container | `State.Status`, `State.Health.Status` (no environment, labels, mounts or health log) |
| event | type, action, name, exit code, signal, image, time |

Off unless installed. On a systemd Linux device with Docker, from the
release's `dist/` folder.

First check that `tentacle --version` says 0.3.65 or later. An older program
does not know `docker-proxy`: the service fails at every start until the
socket fails on systemd's start limit. The same happens after a rollback to an
older version; remove the units then (see Undo).

```sh
getent group docker tentacle   # both must be there
sudo useradd --system --no-create-home --shell /usr/sbin/nologin docker-events-proxy
sudo install -m 0644 docker-events-proxy.socket docker-events-proxy.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now docker-events-proxy.socket
```

`enable` puts the socket under `docker.service` (`docker.service.wants/`), not
`sockets.target`, so Docker must be a systemd service of that name.

Then set this in `/etc/tentacle/tentacle.toml` and `sudo systemctl restart
tentacle`:

```toml
[collectors.docker]
enabled = true
socket = "/run/docker-events-proxy.sock"
```

Undo: set `enabled = false` and restart the Tentacle, then

```sh
sudo systemctl disable --now docker-events-proxy.socket
sudo systemctl stop docker-events-proxy.service
cd /etc/systemd/system && sudo rm -f docker-events-proxy.socket* docker-events-proxy.service*
sudo systemctl daemon-reload
sudo userdel docker-events-proxy
```

An update replaces the `tentacle` program; the running proxy sees that within
30 seconds and exits, and the Tentacle's next connection starts the new one.
The proxy never starts Docker. systemd may be holding Docker's socket, and
then a connect would start a stopped dockerd. Two things prevent that:

- Its units are `PartOf=` and `After=docker.service`, so they go down before
  dockerd and come back after it:

  | Docker | the proxy |
  |---|---|
  | `systemctl stop docker` | socket and service stop first; the socket file is gone and the collector waits, idle |
  | `systemctl start docker`, or at boot | the socket starts again |
  | `systemctl restart docker`, a package upgrade | stopped first, started again after |
  | dockerd crashes and systemd restarts it | 502 while it is down, then restarted with it |
  | dockerd fails and is not restarted | 502 |

- It connects only while `/run/docker.pid` names a live process, and otherwise
  answers 502 without connecting. A host whose dockerd writes another pid file
  (`--pidfile`, `"pidfile"` in `daemon.json`, rootless or snap Docker) always
  gets 502.

What remains: stopping dockerd behind systemd's back (a signal by hand) does
not stop the proxy first, so a question in those seconds can wait on Docker's
socket. Docker's own unit restarts dockerd then anyway.

The collector tries again by itself, waiting up to five minutes between tries;
events of the gap, including those of containers Docker stops as it goes down,
are not replayed.
If the socket unit has failed (say the `docker` group was missing), fix the
cause, then `sudo systemctl reset-failed 'docker-events-proxy*'` and
`sudo systemctl restart docker-events-proxy.socket`.

The list of what should run is in the device's dependency map on the server
(`dist/expected.map.toml` is an example): `expect = "running"` or `"off"`.
Kora records an `expected_missing` would-have when an item expected running
is missing, not active or not installed in every report for 10 minutes,
closes it when the item is back, and changes nothing. A plain one-shot service
is not watched (list its timer); one with `RemainAfterExit=yes` is. A mount
behind an automount counts while its automount point is there. For a
socket-activated service list its `.socket`. Before going back to an older
server, remove the `expect` and `why` lines: it refuses a map that has them. A device that is silent, just booted or in
a planned window is not judged.

### Planned work (FT-1367)

When somebody is working on a device on purpose (an update, a rollback, a
NixOS switch, the Home Assistant app, a macOS update), the stop and start it
causes is not a fault, and Kora should not suggest a fix for it. The work says
so in a small root-owned file, `/run/tentacle-planned` (`/var/run/` on a
Mac):

```
tentacle-planned/1
who=install
what=update
units=tentacle.service
start=<unix seconds>
end=<unix seconds, at most 30 minutes after the start>
```

`what` is one of `update`, `rollback`, `nixos`, `ha_app`, `macos`,
`device_job`. Writers: `dist/install.sh`, `dist/macos/install.sh`, the
rollback the fleet updater runs, `dist/nixos/tentacle.nix` (a start while the
system is already up) and the Home Assistant app's `run.sh`. The Tentacle
believes the file only if it is a plain file owned by root that group and
others cannot write, in a folder only root can write, with an end. Anything
else is no marker, and a log line cannot make one (the field it becomes is
removed from every line first). While it is in force, only what the work
explains is quiet: the stall of the `systemd` collector, the stop timeout of a
unit the marker names (or of a `tentacle*` unit for work on the Tentacle), and
the silence of the device. A crash, another unit, a disk, memory or a drive
dropping in the same minutes is still planned for. A unit that is still failed
when the window ends, and a collector that is still stalled (no "running
again" came), is said again, with `after_planned_work=yes` and its checks. The
list of what was kept quiet is saved with the Tentacle's state, so the restart
the work itself causes does not lose it. The marker is opened without
following a link and the opened file is checked, not its name. The older `/run/tentacle-update` (plain seconds, ten minutes) is still
read, so an old install script and a new Tentacle still agree.

### Other systemd Linux

Without `--pikvm`, the same script installs on any other systemd Linux: no
`rw`/`ro`, no drop-in, and the key is made in `state_dir` on first use.

## Home Assistant app

Inside a Home Assistant app (add-on) the Tentacle runs with `platform =
"ha_app"` (FT-821 H2; example: `dist/ha-app/tentacle.ha-app.toml`):

- The collectors that can't work in a container are off whatever their
  sections say: kmsg, udev, systemd, SMART, packages and Docker. Kernel lines
  still arrive through the host journal.
- The journal collector reads the host journal that the app's `journald: true`
  mounts read-only, through `[collectors.journal] directory =
  "/var/log/journal"` (`journalctl --directory`). Any Tentacle may set
  `directory`; unset, it reads its own system's journal.
- `[collectors.supervisor]` reads seven fixed `info` endpoints at
  `http://supervisor` with `GET` only and the app's own token, named by
  `token_env` (checked only when the collector is on). No redirects, no proxy,
  and one deadline per poll (30 s, or the interval when shorter, never under
  1 s; `interval_s = 0` is refused when the collector is on).
  Each sample lists the open issue types, unhealthy and unsupported reasons
  (`open_issues`, `open_unhealthy`, `open_unsupported`); Kora raises one
  report-only item per name and closes it when the name leaves the list.

## macOS

On a Mac the Tentacle runs with `platform = "macos"` (FT-821 M2 and M3).
Releases carry `tentacle-<version>-aarch64-apple-darwin.tar.gz` (Apple
Silicon only, ad-hoc signed by the linker, no `tentacle-act`).

- A Mac is an allow-list: only the app checks and the Mac collectors run;
  every Linux collector is off whatever its section says. `act = "enabled"`
  is refused (macOS has no `tentacle-act`).
- The binary refuses a config whose platform is not the system it runs on.
  With no config (`--out`) it uses the Mac defaults, unified log included.
- `[collectors.oslog]` reads the unified log from a file that a separate root
  launchd job fills by running only Apple's `/usr/bin/log stream` with a
  fixed predicate (`collectors::oslog::PREDICATE`), in a root-owned folder.
  The Tentacle only reads it, by offset, and follows newsyslog's rotation by
  inode. The file must be a regular file (no link), owned by root or the
  Tentacle's user, and not writable by group or others.
- `[collectors.mac_system]` (no root): launchd jobs from `launchd_labels`
  every poll (a crash loop or a missing job), macOS updates hourly from the
  update preferences and daily from `softwareupdate --list` on AC power,
  security posture daily (SIP, FileVault, firewall, Gatekeeper; each one off
  is a warning) and the disk's SMART status from `diskutil info /`.
- Every event from a Mac carries `os = "macos"`: the pipeline stamps it on
  all of them, the Tentacle's own self-checks and findings included, so
  kora-core's planner never gives one a Linux act or pause step.
- Kora's `mac_*` playbooks record, alert and open tickets only: kernel panic,
  battery needs service, a security setting off, macOS updates waiting, disk
  SMART failing and a launchd job crash loop.

### Install on a Mac

One admin prompt per Mac, no standing sudo rule. From a copy of
`dist/macos/`, with a config that names the device and Kora's public key:

```sh
sudo bash dist/macos/install.sh --config tentacle.toml --kora-pub kora.pub
```

It checks the release like the Linux installer (`gh attestation verify`, run
as the user who ran sudo, then the checksum; a Mac without a signed-in gh
takes `--tarball --sums --attested-elsewhere` after `verify-release.sh
--target aarch64-apple-darwin` on a trusted machine), makes the hidden user
`_tentacle`, installs the binary to `/usr/local/libexec/flynnos/` (it checks
every folder up the path is root's and not writable by others), keeps an
existing `/etc/tentacle/tentacle.toml`, makes `/var/db/tentacle` (`_tentacle`,
0700: key, spool, cursors) and loads two LaunchDaemons:

- `org.flynnos.tentacle-oslog`, as root, runs only `/bin/sh -c 'umask 027;
  /usr/sbin/newsyslog -s -f … oslog.ndjson;
  echo $$ > /var/db/tentacle-oslog/oslog.pid; exec /usr/bin/log stream
  … >> /var/db/tentacle-oslog/oslog.ndjson'`. Root writes only in root-owned
  places: `/var/db/tentacle-oslog` is root:_tentacle 0750 (the file
  root:_tentacle 0640), its errors go to `/var/log`. `_tentacle` can read the
  file but never swap it for a link. The `>>` appends, so a restarted `log`
  never writes over unread lines.
- macOS's own newsyslog rotates it as root
  (`/etc/newsyslog.d/org.flynnos.tentacle-oslog.conf`): past 16 MiB it
  renames it to `oslog.ndjson.0`, makes a new file and stops `log` through
  the pid file; launchd starts a new one. macOS runs it only about once an
  hour (26.5), so the job also runs it on the file at each start.
- A flood can reach the job's `SoftResourceLimits.FileSize` (64 MiB) first.
  `log` then stops, launchd starts the job again and it rotates the full
  file, so new lines are read again within a minute. What was logged in
  between is lost. If the file is rotated twice before the Tentacle reaches
  its end, the Tentacle still reads `.0` before the new file; a third
  rotation loses the middle one.
- The predicate leaves out three kernel lines that filled the file within
  minutes (FT-1852): `SID … fClientTask … not found`, the QUIC flow
  statistics line and the Skywalk `ifflags` line. Other kernel errors,
  faults, panics and I/O errors are kept.
- `org.flynnos.tentacle`, as `_tentacle`, at background priority; its stderr
  is `/var/log/org.flynnos.tentacle.err`.

It prints the device key's fingerprint to accept in Kora. Running it again
with a new version upgrades (the key and config are kept; the log job is
reloaded only if its plist changed; when the fleet updater goes back to the
old program it also puts the old log job back). `sudo bash dist/macos/uninstall.sh`
removes the jobs, the newsyslog entry and the binary and keeps the key;
`--purge` also removes the config, key, spool, logs and the user. The
`mac-install.yml` workflow (weekly and by hand) runs the whole install, the
append, rotation and size checks, and the uninstall on a GitHub macOS runner.
