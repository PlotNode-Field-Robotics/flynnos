---
id: flynnosd ca trust-bundle
kind: cli
summary: flynnosd ca trust-bundle
spec_hash: 01628f34308c54b3
---

# flynnosd ca trust-bundle

Prints the CA's public key line: what a managed host puts in `TrustedUserCAKeys` so that it accepts certificates FlynnOS signs.

```
flynnosd ca trust-bundle | ssh root@nuc 'cat > /etc/ssh/flynnos_ca.pub'
```

It is public: safe to copy anywhere. The host also needs an `AuthorizedPrincipalsFile` for the `flynnos` account listing `<id>-ops` and `<id>-logs`, and `scripts/flynnos-run` installed as the forced command.
