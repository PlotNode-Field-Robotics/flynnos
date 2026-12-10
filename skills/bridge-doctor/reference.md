# Bridge doctor: reference

Rests on: RL-51, F-059, F-061.2, `docs/gem/cli/flynnos_bridge_doctor.md`, `crates/flynnos-config/src/bridge.rs`. The command's help page is the authority; this is a reading guide.

## Reading the lines

`LEVEL  surface  check  detail`. `FAIL` stops a door working; `WARN` works but is fragile or loose; `OK` is fine. The doctor exits 1 on any `FAIL`.

## Checks, what they mean, the usual cure

| Check | Meaning | Usual cure (by whom) |
|---|---|---|
| `entries` FAIL | No Claude app on this Mac has a `flynnos` entry | Flynn adds the entry (see `onboard`) |
| `bridge` WARN | The entry is not wrapped by `flynnos-bridge`: after sleep or a network change the app needs a restart | Flynn wraps the entry; until then restart the app |
| `command` WARN | The entry is a local door, not ssh; the ssh checks are skipped | None needed |
| `options` FAIL | `BatchMode=yes` or `IdentitiesOnly=yes` missing: a prompt would hang the app, or ssh may offer the wrong key | Flynn edits the entry |
| `options` WARN | No `ServerAliveInterval`: a dead connection after sleep is noticed late | Flynn edits the entry |
| `user` FAIL | Signs in as the wrong Unix user; the forced command lives on `flynnos` ("Connection closed") | Flynn edits the entry |
| `host key` FAIL | ARCADE's host key is not in `known_hosts` | Flynn connects once by hand and checks the key; you never override a host key |
| `key` FAIL | No `-i KEY`, the key file is missing, is not a plain file, or its mode lets others read it (ssh refuses it) | Flynn fixes the file; report |
| `fingerprint` WARN | The `.pub` beside the key is missing or unreadable | Flynn restores it; report |
| `one key each` FAIL | Two apps share one key; ARCADE cannot tell them apart | Flynn gives each app its own key |
| narrow-door WARN (on ARCADE) | A forced-command line lacks `restrict`, or lists forwarding after it | Flynn edits `authorized_keys`; never you |
| key limits WARN (on ARCADE) | A managed line has no `from=`, a `from=` outside `[ssh] allowed_from`, or a worker key is expired, near its end, or lacks its `expiry-time` | Flynn, through config; never you |
| key limits "NOT checked" WARN | The limits could not be read; the message says why | Report the reason |

## `--live` failures in plain words

| The doctor says | Likely cause | Next |
|---|---|---|
| ARCADE did not accept this key | The key's line is not in `authorized_keys`, or it expired | Report; Flynn checks the line |
| the host key is unknown or changed | First connection, or the host key changed | Report; never override |
| the host name does not resolve here | Away from home, or the VPN or tailnet is down | Check the network, retry |
| ARCADE is not answering on SSH | Asleep, off, or on another network | Check the network, then `flynnosd status` if you can reach a shell |
| the service refused this client | The service refused it for a reason in brackets | Report the reason as shown |
| the forced command did not speak MCP | Wrong Unix user, a broken forced command, or the service is down | `flynnosd status`; report |

## Report template

> FlynnOS unreachable since <time>. `flynnos bridge doctor --live`: FAIL <surface> <check>: <detail>. I have not changed anything. Needed from Flynn: <the one step>. Not recorded while down: <list>.
