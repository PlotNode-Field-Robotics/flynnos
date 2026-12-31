---
id: tentacle-fleet
kind: command
summary: Keeps every device's Tentacle on the newest released version, one at a time, and rolls back a bad one
spec_hash: b76648c565e8e163
---

# tentacle-fleet

`tentacle-fleet` keeps the [Tentacle](../command/tentacle.md) on every device on the newest release. A timer on ARCADE runs it every 30 minutes. It first checks that the release really was built by the FlynnOS release workflow from code on the main branch, and refuses it if not. Then it updates ARCADE first, and the other devices one at a time only after ARCADE is healthy. A device that does not come back healthy gets the old version back, the rollout of that version stops and a ticket is filed. A device that is off is tried again at the next run. While a ticket about a problem on a device is open, the same problem on that device again (also with a newer release) is a comment on it that says how many times it was seen; once the ticket is closed, the next time files a new one.

To stop all Mac updates, make a file named `hold-mac` in its state folder with the reason inside; delete it to let them update again. A release that was stopped has a file `halted-VERSION` there; delete it to try that version again. The state folder is `/var/lib/tentacle-fleet`. The full rules are in `deploy/arcade-update/README.md` in the code.

## Commands

### tentacle-fleet

Does one run and prints one line about what it did. `--dry-run` decides and prints, and changes and writes nothing. A word it does not know, such as a mistyped `--dry-run`, stops it before it does anything. It exits 0 when all went well, 2 when it could not start, 3 when a release's files did not check out and 1 for any other failure.

Changes: may install a new Tentacle on your devices, write its own state folder, and file tickets and status updates.

```
tentacle-fleet --dry-run
```

`tentacle-fleet --help` prints the usage.

## See also

- [tentacle](../command/tentacle.md): the program it updates
- [flynnosd](../command/flynnosd.md): the service it works with
