---
id: flynnosd verify
kind: cli
summary: flynnosd verify
spec_hash: 779e0e8c31fb20cd
---

# flynnosd verify

`flynnosd verify` is the custody check: it proves the history on disk is the history that was written. It never writes: the store is opened read-only (no create, no header write, no cut, no sync), so it works from a read-only unit and beside the running service. It does three things:

- re-hashes the whole DISC chain from the store (the same replay start-up does, held in memory, so it needs about the memory the service has) and names the first record that does not verify. A store that ends in a torn write is scanned again up to three times, half a second apart, because the service may be mid-append; only a tail that stays torn is a failure. A missing or zero-length store is a failure, never "empty";
- checks every blob the chain records: the file must be there, be a plain file (not a link) of the recorded size, still the same file once opened, and hash to its name;
- compares the chain head with every witness (a place that remembers a head). A witness may be behind the chain, but a witness ahead of it, or holding a different hash for a record the chain has, is a failure. The first witness is `checkpoints`: the signed C2SP checkpoints the service writes under `<data dir>/checkpoints/` (see `custody.checkpoint_every`). Every stored one must be signed by a key listed in `checkpoints/vkeys` under its origin whose public key is the configured card key (`sextant.card_key`, read from the secrets store) or one `flynnosd sextant keygen --rotate` retired, kept in the secrets store as `<card_key>-retired` (a key in `vkeys` or in the data dir's `sextant/card-keys.json` is not trusted), cover no more records than the chain has, and carry the chain's own Merkle root (RFC 6962, one leaf per record, the leaf data the raw 32-byte record hash) and head at its size; the newest is the head compared. No checkpoints yet (`holds no head yet`) is not a failure.

Run it as the service user or root: it reads the card key and the retired keys from the secrets store, which must be private and owned by the service user (root may read it); anyone else gets `cannot be pinned`. It prints a few plain lines and exits 0 when everything agrees, 1 on any mismatch or any check that could not run (including a missing, zero-length or still-torn store; verify never repairs anything).

```
flynnosd verify
sudo -u flynnos flynnosd verify --data-dir /var/lib/flynnos
```

```
chain: ok, 6 records, head seq 5 hash 9f2c...
blobs: ok, 2 referenced, all present and matching
witness checkpoints: ok, agrees at head seq 5
result: ok
```

Why: tampering, disk rot and a bad restore all look the same from here (a record or blob that no longer matches its hash), so one nightly run catches all three (orientation Stage 9, FT-202). `flynnos-verify.service` and `flynnos-verify.timer` are the systemd templates that run it every night.

A rewritten or cut history shows as `witness checkpoints: FAILED` with a `problem:` line naming the checkpoint file (`history rewritten?` or `history cut short?`). The service also stops signing new checkpoints on top of such a chain and logs why.
