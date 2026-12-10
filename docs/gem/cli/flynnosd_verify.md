---
id: flynnosd verify
kind: cli
summary: flynnosd verify
spec_hash: 01c342c315b1725f
---

# flynnosd verify

`flynnosd verify` is the custody check: it proves the history on disk is the history that was written. It only reads, so it is safe to run beside the running service. It does three things:

- re-hashes the whole DISC chain from the store (the same replay start-up does) and names the first record that does not verify;
- checks every blob the chain records: the file must be there, be a plain file of the recorded size, and hash to its name;
- compares the chain head with every witness (a place outside the ledger that remembers a head). A witness may be behind the chain, but a witness ahead of it, or holding a different hash for a record the chain has, is a failure. No witness exists yet, so the report says `no witnesses yet`; that is not a failure.

It prints a few plain lines and exits 0 when everything agrees, 1 on any mismatch or any check that could not run (including a missing or torn store; verify never repairs anything).

```
flynnosd verify
sudo -u flynnos flynnosd verify --data-dir /var/lib/flynnos
```

```
chain: ok, 6 records, head seq 5 hash 9f2c...
blobs: ok, 2 referenced, all present and matching
witnesses: no witnesses yet
result: ok
```

Why: tampering, disk rot and a bad restore all look the same from here (a record or blob that no longer matches its hash), so one nightly run catches all three (orientation Stage 9, FT-202). `flynnos-verify.service` and `flynnos-verify.timer` are the systemd templates that run it every night.
