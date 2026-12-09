---
id: flynnosd.sextant.card_key
kind: config-key
summary: flynnosd config key `sextant.card_key`
spec_hash: 760bc63b8ce77210
---

# flynnosd.sextant.card_key

`[sextant] card_key` is the NAME of the secret that holds the card signing key, never the key. Default `sextant-card-key`. Make the key with `flynnosd sextant keygen`. A value that is not a name (letters, digits, `.`, `_`, `-`) is refused, and `flynnos.toml` accepts this key name without calling it a secret.

```toml
[sextant]
card_key = "sextant-card-key"
```
