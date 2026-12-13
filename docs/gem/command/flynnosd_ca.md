---
id: flynnosd ca
kind: command
summary: Make and inspect the key FlynnOS uses to sign short-lived SSH certificates for your devices
spec_hash: 687b3e795e001c8f
---

# flynnosd ca

`flynnosd ca` manages the SSH certificate authority (CA): one key that lets FlynnOS reach a managed machine over ssh without leaving a long-lived key on it. For each ssh operation FlynnOS signs a certificate that lasts 15 minutes and is limited to one source address. You touch this once when you set up a device, and again when you add a host that must trust the CA.

The private key lives in `secrets/ca/` inside the data folder. It is never exported and never printed. Run these commands as the service's user (for example `sudo -u flynnos flynnosd ca status`), so the files belong to the service. The commands read the same settings file and data folder as the service; see [flynnosd](../command/flynnosd.md) for `--config` and `--data-dir`. If there is no data folder yet they stop and say so.

## Commands

### flynnosd ca init
<!-- gem: cli/flynnosd ca init | 74ab06b864f05415 -->

Use: `flynnosd ca init`

Makes the CA key, once, with `ssh-keygen` (an ed25519 key with no passphrase).

Changes: creates the secrets folder if needed and writes the CA key into `secrets/ca/` in the data folder. It refuses to replace an existing key.

It prints where the key was made and the fingerprint, then points you to `trust-bundle`.

```
sudo -u flynnos flynnosd ca init
```

### flynnosd ca status
<!-- gem: cli/flynnosd ca status | 17e26a2e969b0957 -->

Use: `flynnosd ca status`

Shows the CA's fingerprint, how long certificates live (15 minutes) and the `source_address` that goes into every certificate.

Changes: nothing, it only looks.

If there is no CA yet it says so and exits 3. If `source_address` is not set in the `[ssh]` settings it tells you certificates cannot be signed. Use it to check that the fingerprint matches what your hosts trust.

```
sudo -u flynnos flynnosd ca status
```

```
fingerprint: SHA256:abc123exampleexampleexampleexampleexample
certs live 15 minutes
source-address in every cert: 192.0.2.10
```

### flynnosd ca trust-bundle
<!-- gem: cli/flynnosd ca trust-bundle | 01628f34308c54b3 -->

Use: `flynnosd ca trust-bundle`

Prints the CA's public key line: what a managed host puts in `TrustedUserCAKeys` so that it accepts the certificates FlynnOS signs.

Changes: nothing, it only prints. The line is public, safe to copy anywhere.

The host also needs an `AuthorizedPrincipalsFile` for the `flynnos` account listing `<id>-ops` and `<id>-logs`, and `scripts/flynnos-run` installed as the forced command.

```
sudo -u flynnos flynnosd ca trust-bundle | ssh admin@host.example 'cat > /etc/ssh/flynnos_ca.pub'
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes
