---
id: periscope.webhook.listen
kind: config-key
summary: periscope config key `webhook.listen`
spec_hash: 98253310accd04ac
---

# periscope.webhook.listen

`[webhook] listen` in the `flynnos-periscope` config is where PERISCOPE takes GitHub's webhook deliveries: a loopback address and port. With it, GitHub tells PERISCOPE about a merge or a CI run the moment it happens, so `brief` shows it within seconds instead of up to a minute later. The minute poll keeps running as the safety net.

```toml
[webhook]
listen = "127.0.0.1:8790"
secret_file = "/etc/flynnos/secrets/github-webhook"
```

Only a loopback address is accepted (`127.0.0.1` or `::1`, with a port); anything else stops the config, because nothing listens beyond loopback without a sign-in (RL-57). Caddy is the door: it proxies the one exact path `/hooks/github` on the Portal host, every method, to this address (`PERISCOPE_HOOK_UPSTREAM` in Caddy's environment, `127.0.0.1:8790` when unset). The signature on each delivery is the sign-in: see `periscope.webhook.secret_file`.

Example: GitHub posts a `pull_request` delivery for `example-org/app`; the signature checks out, so PERISCOPE answers `204` and polls that owner's repositories now instead of in up to 60 seconds.

Why: webhooks are fast but can be lost or forged, so a delivery is never a fact by itself. It only brings the next poll forward, and the poll reads GitHub as before; a forged or missing delivery cannot put anything in `state.json` the poll would not.

Without `[webhook]` (the default) nothing listens and PERISCOPE polls as before.
