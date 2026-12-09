---
id: flynnosd sextant keygen
kind: cli
summary: flynnosd sextant keygen [--rotate]
spec_hash: 77adc8f071d30bc1
---

# flynnosd sextant keygen

Makes the key that signs the anchor card, and stores its 32-byte seed in the secrets store under the name in `[sextant] card_key` (default `sextant-card-key`). Run it once on the box, as the service's user. It prints only the key id (`kid`) and the public key; the seed is never printed, logged or put in a file you can read by accident.

```
flynnosd sextant keygen
flynnosd sextant keygen --rotate
```

If a key exists, plain `keygen` refuses and names its `kid`. `--rotate` replaces it and keeps the old public key listed (`prev`) in `<data>/sextant/card-keys.json`. Cards signed with the old key stop verifying against the new one, so treat a rotation as a deliberate step. The service reads the key when it starts: restart it, then `flynnosd status` shows `"card":"signed"`. With no key the card is served unsigned and status shows `"card":"unsigned"`.

Secrets are not exported or backed up, so after a restore the key is made again (a new `kid`).
