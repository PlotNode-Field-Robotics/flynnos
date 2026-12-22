---
id: flynnosd.store
kind: settings
summary: The [store] and [custody] parts of the service settings: how the history is written to disk, checked at start and signed
spec_hash: 959e34d5c0f63f58
---

# flynnosd.store

These settings say how the service keeps its history, the ledger every change is recorded in. `[store]` is about the file on disk: when it is forced to the disk, what happens after a crash, and whether the whole history is checked at start. `[custody]` is about signed checkpoints, small signed notes that promise what the history looked like at a moment. The defaults are the safe choice. You touch these only when you have a reason, and almost never to go faster.

Danger: `store.sync = "manual"` can lose the newest records after a power cut, and a `refuse` or a changed `store.recovery` can stop the service from starting after a crash. Keep the defaults on a machine that holds the real history, and back up first with `flynnosd export`.

All of these are read once, when the service starts. To change them, edit `flynnosd.toml` (in `flynnos.toml` the same keys sit under `[service.store]` and `[service.custody]`), run `flynnos check`, then `flynnos apply --dry-run` to see the lines, then `flynnos apply --yes --why "reason"` and add `--restart`, because the service needs a restart to read them. A change to any `[store]` key is a NEEDS-YES line: `flynnos apply` will not do it unless you pass `--yes`. A bad value stops the service from starting, and the message names the key.

## Example

```toml
[store]
sync = "always"
recovery = "truncate"
verify_on_start = true

[custody]
origin = "log.example/home"
checkpoint_every = 1000
```

## Settings

### store.sync
<!-- gem: config-key/flynnosd.store.sync | bb6fb9d863924008 -->

Value: always|manual, default always

When the service forces its writes to the disk. `always` is the default: after every batch of records it asks the operating system to write them out, so a record the service has confirmed survives a power cut. With `manual` it never does this by itself, and a power cut can lose the newest records and leave a half-written last frame. Leave it at `always`. Any other value is refused.

```toml
[store]
sync = "always"
```

### store.recovery
<!-- gem: config-key/flynnosd.store.recovery | c34c08194124bcbb -->

Value: truncate|refuse, default truncate

What the service does at start when the last write was cut short, for example by a crash. With `truncate`, the default, it cuts the file back to the last whole batch. Before cutting, it copies the removed bytes into `recovered/` in the data folder as `disc-tail-<time>.bin` and logs a warning, so nothing is thrown away unseen. If the disk is too full for that copy, nothing is cut: the service starts read-only (health says `read_only`) until it is restarted with free space. With `refuse` it stops and leaves the file alone for you to look at. Damage anywhere but the very end is never repaired by either choice. If the unreadable end is bigger than 16 MiB, the service will not cut it even with `truncate`: restore from an export or inspect the file.

If the service will not start and says `corrupt frame at byte N`, the damage is not a cut-short last write, and good history may follow it. To recover:

1. Stop the service and copy `disc.seg` somewhere safe. Work from that copy.
2. Look at the bytes from N on, and check your newest export. Restoring that export is the usual fix.
3. Cut the file to N bytes (`truncate -s N disc.seg`) only if you know that everything after N is bad: it removes every record from there on.
4. Start the service again and run `flynnosd verify`.

```toml
[store]
recovery = "refuse"
```

### store.verify_on_start
<!-- gem: config-key/flynnosd.store.verify_on_start | e2c3e78c9507845b -->

Value: bool, default true

Whether the service re-checks the whole hash chain every time it starts. The default is `true`. With it on, a history that has been altered or does not add up stops the start with an error. With `false` the service starts without that check, which is faster on a very large history but means damage is found later. `flynnosd verify` does the same check at any time, without changing anything.

```toml
[store]
verify_on_start = true
```

### custody.checkpoint_every
<!-- gem: config-key/flynnosd.custody.checkpoint_every | 5271790335a14aaa -->

Value: 1..10000000 records, default 1000: a signed checkpoint every this many records, plus one a day regardless

How many records go by between two signed checkpoints. A whole number from 1 to 10000000. The default is 1000. A checkpoint is also written once a day when nothing changed, and the first one as soon as the history has a record. Seals count as records, the same count `flynnosd verify` prints.

Each checkpoint is a small text file in the C2SP checkpoint format under `checkpoints/` in the data folder. It holds the log name, the record count, a Merkle root over every record's hash, the time, the newest record, and a digest of the procedures in force. It is signed with the card key. Without a card key (`flynnosd sextant keygen` makes it) none are written and the log says so. Writing them more often means a rewrite of recent history is caught sooner by `flynnosd verify`.

```toml
[custody]
checkpoint_every = 500
```

### custody.origin
<!-- gem: config-key/flynnosd.custody.origin | 8fef7c115e38b038 -->

Value: log name (signed-note key name: no spaces, no +, up to 200 characters, not starting with flynnos-card), default flynnos/disc: the origin line of every signed checkpoint and the name of its key

The log's name: the first line of every checkpoint and the name of the key that signs it. The default is `flynnos/disc`. Pick a name that is unique to this machine, written like a web address without `https://`, for example `log.example/home`. It need not exist on the internet. No spaces, no `+`, at most 200 characters, and it may not start with `flynnos-card`.

Change it only once, before checkpoint files are copied anywhere outside this machine. A new name starts a new key name: the next checkpoint adds a line to `checkpoints/vkeys`, and checkpoints already written still verify under their old name. Outside witnesses tell logs apart by this name, so two machines must never share one.

```toml
[custody]
origin = "log.example/home"
```

## See also

- [flynnosd](../settings/flynnosd.md): the data folder, the log and the health page
- [flynnos](../settings/flynnos.md): the file these settings live in, and how a change is applied
