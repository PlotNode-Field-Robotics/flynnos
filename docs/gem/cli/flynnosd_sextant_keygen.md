---
id: flynnosd sextant keygen
kind: cli
summary: flynnosd sextant keygen [--rotate]
spec_hash: 77adc8f071d30bc1
---

# flynnosd sextant keygen

Makes the key that signs the anchor card, and stores its 32-byte seed in the secrets store under the name in `[sextant] card_key` (default `sextant-card-key`). Run it once on the box, as the service user (for example `sudo -u flynnos flynnosd sextant keygen`), not as plain root: files root makes in the secrets store are root's, and the service could not read them. (`flynnosd verify`, which only reads, may run as the service user or root.) It prints only the key id (`kid`) and the public key; the seed is never printed, logged or put in a file you can read by accident.

```
flynnosd sextant keygen
flynnosd sextant keygen --rotate
```

If a key exists, plain `keygen` refuses and names its `kid`. `--rotate` replaces it and keeps the old public key twice: in the secrets store as `<card_key>-retired`, the list `flynnosd verify` trusts for checkpoints signed before the rotation, and listed (`prev`) in `<data>/sextant/card-keys.json` for `brief`, which is shown but never trusted. Cards signed with the old key stop verifying against the new one, so treat a rotation as a deliberate step. The service reads the key when it starts: restart it, then `flynnosd status` shows `"card":"signed"`. With no key the card is served unsigned and status shows `"card":"unsigned"`.

Secrets are not exported or backed up, so after a restore the key is made again (a new `kid`).
