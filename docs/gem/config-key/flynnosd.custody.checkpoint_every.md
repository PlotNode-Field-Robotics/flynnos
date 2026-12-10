---
id: flynnosd.custody.checkpoint_every
kind: config-key
summary: flynnosd config key `custody.checkpoint_every`
spec_hash: 5271790335a14aaa
---

# flynnosd.custody.checkpoint_every

`[custody] checkpoint_every` is how many ledger records go by between two signed checkpoints. Whole number from 1 to 10000000; default 1000. A checkpoint is also written once a day even when nothing changed, and the first one as soon as the ledger has a record. Records here are every record in the chain, seals included (the same count `flynnosd verify` prints).

Each checkpoint is a small text file in the C2SP checkpoint format (origin, record count, Merkle root, then `time`, `head` and `skills` lines), signed with the card key, under `<data dir>/checkpoints/`. The Merkle tree is RFC 6962 with one leaf per record: a leaf's data is the record's chain hash as its raw 32 bytes (not the hex text), so each leaf hashes as SHA-256(0x00 || hash). Catching up on a long chain takes the hashes in runs of at most 50000, so the service never waits on it. With no card key (`flynnosd sextant keygen` makes it) none are written and the log says so.

```toml
[custody]
checkpoint_every = 500
```

Why: a signed checkpoint is a promise about the whole history up to that record; writing them often means a rewrite of recent history is caught by `flynnosd verify`, and the daily one dates which procedures (the skills digest) were in force.
