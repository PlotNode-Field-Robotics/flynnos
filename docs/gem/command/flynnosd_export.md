---
id: flynnosd export
kind: command
summary: Copy the data folder into one checked file, unpack it on another machine, and prove the history is intact
spec_hash: 8fef7802b2ce8da6
---

# flynnosd export

These commands move and check FlynnOS's memory, the data folder: `export` packs it into one file, `import` unpacks that file on a new machine, and `verify` proves the history on disk is the history that was written. You use `export` and `import` to move FlynnOS to another machine or to take a backup, and `verify` any time you want to know the data is sound.

Read this first: the archive does not hold everything. Never copied are the `secrets` folder (device passwords, the card signing key, the service's own SSH key), the `auth` folder (remote app grants and the owner PIN hash) and the `show` and `previews` folders (`previews` is a cache, made again from the files), plus the lock file and the MCP socket. After an import you make those again on the new machine: a new card key with `flynnosd sextant keygen`, and new grants and secrets. The `device` tool's SSH key is made new at the first start, so each machine has to trust that new key again. The archive file itself holds your whole history in the clear, so keep it as private as the data folder.

`export` and `import` need the service stopped, because they take the same lock the service holds. If it is running they refuse and print how to stop it. `verify` is the opposite: it only reads, and is safe beside the running service. The options every command takes are on the [flynnosd](../command/flynnosd.md) page.

## Commands

### flynnosd export
<!-- gem: cli/flynnosd export | 0fd530f1a67f0684 -->

Use: `flynnosd export FILE [--despite-checkpoint-failure]`

Copies the data folder into one archive file, checks the ledger first, then reads the archive back to prove it is whole.

Changes: writes one new file. The data folder is not changed.

It refuses when the file already exists (it never overwrites), when the file would be inside the data folder, when the service is running, and when the folder holds an unfinished import. It first checks the ledger and compares it with the signed checkpoints, as `verify` does, and prints `store verified: N records`. If a checkpoint disagrees, or checkpoints are missing where there should be some, it exports nothing and lists each problem: a history cut short looks whole on its own, and copying it would push out the good copies. It also prints what to do. `--despite-checkpoint-failure` makes a rescue copy anyway. It writes to `FILE.part`, reads that back, and only then renames it to FILE, so a failed export leaves no half file under the real name. The file is private to your user (mode 0600). On success it prints how many files and bytes it packed and a `sha256` line: write that down, because `import --sha256` can use it to catch a damaged copy.

```
flynnosd export /backups/flynnos-2026-12-13.flynnosx
```

```
store verified: 1204 records
exported 57 files, 4812930 bytes to /backups/flynnos-2026-12-13.flynnosx
sha256 5d41402abc4b2a76b9719d911017c5925d41402abc4b2a76b9719d911017c592
```

### flynnosd import
<!-- gem: cli/flynnosd import | f4a5267529b6c3fc -->

Use: `flynnosd import FILE [--sha256 HEX]`

Checks an archive made by `export` and unpacks it into an empty data folder.

Changes: fills the data folder. It only ever writes into an empty folder (the lock file and the MCP socket folder do not count), never over existing data.

It checks the whole archive before it touches the folder, so a damaged, cut or tampered file is refused first. It then unpacks into a staging folder, checks the ledger there, and moves the files into place. An `IMPORT-INCOMPLETE` marker stays in the folder until the very end: if the import is interrupted, `run` and `export` refuse that folder, and you empty it and import again. On any failure it removes what it wrote and says `import failed, nothing was kept`. Ownership matches the data folder, so `sudo` import into a service-owned folder keeps the service's ownership.

On Linux it refuses to fill your per-user default folder, because the service reads `/var/lib/flynnos`: run it with `sudo` or give `--data-dir`. It also refuses when the installed service uses a different folder than the one you would fill. On success it prints `IMPORTED INTO: <folder>` and tells you to run `flynnosd install` next.

Moving from a Mac to a Linux box: `flynnosd export` on the Mac, copy the file over, then on the new machine run `sudo flynnosd install --no-start`, `sudo flynnosd import FILE`, and start the service. Installing with a start first would create a new empty history in the folder, and then import would refuse it.

The archive carries the old machine's `checkpoints` folder but not the card key that signed it. On the new machine `verify` and `export` therefore fail until you make a new key with `flynnosd sextant keygen`, move the imported `checkpoints` folder out of the data folder (keep it, it is the old machine's record) and restart the service, which signs a new one within seconds.

```
sudo flynnosd import /backups/flynnos-2026-12-13.flynnosx --sha256 5d41402abc4b2a76b9719d911017c5925d41402abc4b2a76b9719d911017c592
```

### flynnosd verify
<!-- gem: cli/flynnosd verify | 779e0e8c31fb20cd -->

Use: `flynnosd verify`

Proves the history on disk is the history that was written, and says which record is the first bad one if it is not.

Changes: nothing, it only looks. The store is opened read-only (nothing created, cut or synced), so it works from a read-only systemd unit and beside the running service.

It does three things:

- Re-hashes the whole ledger chain and names the first record that does not verify. This reads the whole store into memory, so it needs about what the service itself uses. A store that ends in a half-written record is read again up to three times, half a second apart, because the service may be in the middle of a write; only a tail that stays torn is a failure. A missing or empty store is a failure, never "empty".
- Checks every blob the chain names: the file must exist, be a plain file (not a link) of the recorded size, and hash to its name.
- Compares the chain head with every witness, a place that remembers a head. The only witness today is `checkpoints`, the signed checkpoints the service writes under `checkpoints/` in the data folder. A witness may be behind the chain. A witness ahead of it, or holding a different hash for a record the chain has, is a failure. Each stored checkpoint must be signed by the current card key or by one that `flynnosd sextant keygen --rotate` retired (a key found only in `checkpoints/vkeys` or `sextant/card-keys.json` is not trusted). Having no checkpoint is fine when no card key was ever made, or when the history is less than a day old. With a card key and an older history it is a failure, because the service signs the first one within seconds: either the files were deleted, or the key is new and the service needs a restart. Leftovers are a failure too: a `checkpoint` file that matches no stored one, or records that piled up for more than two days after the newest one.

Run it as the service's user or as root, because it reads the card keys from the secrets store, which must be private and owned by the service's user; anyone else gets `cannot be pinned` or `cannot be told`. It exits 0 when everything agrees and 1 on any mismatch or any check that could not run. It never repairs anything.

```
sudo -u flynnos flynnosd verify --data-dir /var/lib/flynnos
```

```
chain: ok, 6 records, head seq 5 hash 9f2c...
blobs: ok, 2 referenced, all present and matching
witness checkpoints: ok, agrees at head seq 5
result: ok
```

Tampering, disk rot and a bad restore all look the same from here, a record or blob that no longer matches its hash, so one nightly run catches all three. A rewritten or cut history shows as `witness checkpoints: FAILED` with a `problem:` line naming the checkpoint file (`history rewritten?` or `history cut short?`). The service also stops signing new checkpoints on top of such a chain and logs why.

## Options

### flynnosd --despite-checkpoint-failure
<!-- gem: cli/flynnosd --despite-checkpoint-failure | 3e228e7a0e2c374f -->

Use: `--despite-checkpoint-failure`: export a rescue copy although the signed checkpoints are missing or disagree; the archive is not vouched for

Belongs to `flynnosd export`. Makes a copy although the signed checkpoints are missing, damaged or disagree with the history, which export otherwise refuses. Use it by hand to save what is on a damaged box before you repair or restore it; never put it in a nightly job. It prints every checkpoint problem and a warning that the archive is not vouched for: its history may be cut short or rewritten, so keep it apart from your good backups. The history itself must still replay. A broken, half-written or missing store is refused with the flag too. Any other command refuses the flag.

```
flynnosd export /backups/rescue-2026-12-13.flynnosx --despite-checkpoint-failure
```

### flynnosd --sha256
<!-- gem: cli/flynnosd --sha256 | c99e354a3dd1cfc6 -->

Use: `--sha256` HEX: import refuses unless the archive digest matches

Belongs to `flynnosd import`. The archive's expected fingerprint, as the `sha256` line `export` printed (64 hex digits; capitals are fine). If the archive's own fingerprint is different, import stops after checking the archive and before it touches the data folder. Use it when the file travelled by a route you do not fully trust. Any other command refuses the flag.

```
flynnosd import flynnos.flynnosx --sha256 5d41402abc4b2a76b9719d911017c5925d41402abc4b2a76b9719d911017c592
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes
- [flynnosd install](../command/flynnosd_install.md): put the service on the new machine
