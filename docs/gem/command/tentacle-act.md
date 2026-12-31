---
id: tentacle-act
kind: command
summary: The Tentacle's root helper: checks one signed order from Kora and runs only allowed steps; off by default
spec_hash: deb2560f3b3c57d5
---

# tentacle-act

`tentacle-act` is the only part of the Tentacle that can change anything on a device, and it is off unless you turn it on. It reads one order that Kora signed, checks the signature, the device, the age of the order and that it was not used before, then checks every step against a fixed list built into the program. Only then does it run the steps, with no shell, and prints the result as one JSON line.

It refuses everything unless the config says `act = "enabled"`. It runs on Linux only, and is started by its own socket, not by you. It always reads `/etc/tentacle/tentacle.toml`: there is deliberately no option to use another config. The units, mount points and containers it may touch are listed there, under `[act_helper]`; some units, such as SSH and the Tentacle itself, are refused whatever the list says.

## Commands

### tentacle-act

Reads an order on standard input. It exits 0 when every step worked, 1 when one failed and 2 when the order was refused, with the reason in the answer. `--dry-run` checks the order and shows what it would do without running it.

Changes: whatever the signed order asks for and the fixed list allows. With `--dry-run`, nothing.

```
tentacle-act --dry-run < order.json
```

`tentacle-act --version` prints the version.

## See also

- [tentacle](../command/tentacle.md): the probe that passes orders on
