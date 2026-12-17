---
id: periscope
kind: settings
summary: The [webhook] part of the PERISCOPE config: let GitHub tell PERISCOPE about a merge or a CI run the moment it happens
spec_hash: 05e22fbf4a828bf4
---

# periscope

PERISCOPE is the small service that reads GitHub for FlynnOS, so `brief` can show merges, failing builds and open pull requests. By itself it asks GitHub once a minute. The `[webhook]` part of its config file lets GitHub knock instead, so `brief` is up to date within seconds. You would add it once you want faster news, and leave it out otherwise: without `[webhook]` nothing listens and PERISCOPE polls as before.

The webhook address is reachable from the internet through Caddy, so the secret in `secret_file` is the only lock on it. Never put the secret in the config file, in the repository or in a chat. PERISCOPE has its own config file, apart from `flynnos.toml` and the service settings (`/etc/flynnos/periscope.toml` in the shipped unit). It reads the file once when it starts. To change a setting: edit the file, check it with `flynnos-periscope check-config --config FILE`, then restart the unit with `sudo systemctl restart flynnos-periscope.service`. A value that is not allowed stops it from starting, and the message names the key.

A delivery is never taken as a fact. It only brings the next poll forward, and the poll reads GitHub as before, so a forged or lost delivery cannot put anything into `state.json` that the poll would not.

## Example

```toml
[webhook]
listen = "127.0.0.1:8792"
secret_file = "/etc/flynnos/secrets/github-webhook"
min_gap_s = 30
```

## Settings

### webhook.listen
<!-- gem: config-key/periscope.webhook.listen | 98253310accd04ac -->

Value: string, required: a loopback address and port such as 127.0.0.1:8790 where PERISCOPE takes GitHub webhook deliveries; Caddy proxies the one path /hooks/github on the Portal host to it, and any address beyond loopback is refused

The loopback address and port where PERISCOPE takes GitHub's deliveries. Required in `[webhook]`. Only `127.0.0.1` or `::1` with a port is accepted; anything else stops the config, because nothing may listen beyond loopback without a sign-in. Caddy is the door: it passes the one exact path `/hooks/github`, every method, on the Portal host to this address. Caddy takes the address from `PERISCOPE_HOOK_UPSTREAM` in its environment, and `127.0.0.1:8790` when that is unset, so set it if you use another port. The remote door of the service also defaults to port 8790.

When a signed delivery for a repository PERISCOPE watches arrives, PERISCOPE answers `204` and polls the repositories of that token soon, within the gap set by `min_gap_s`. GitHub's own `ping` is answered `204` too. Only the events `pull_request`, `workflow_run`, `workflow_job`, `check_suite`, `push` and `release` are used.

```toml
[webhook]
listen = "127.0.0.1:8792"
secret_file = "/etc/flynnos/secrets/github-webhook"
```

### webhook.secret_file
<!-- gem: config-key/periscope.webhook.secret_file | 722f5fd501a93c34 -->

Value: absolute path, required: the file holding the webhook secret GitHub signs each delivery with (HMAC-SHA256, X-Hub-Signature-256); one word of at least 20 characters, mode 0600 or 0400, owned by the service user; never logged

The absolute path of the file that holds the webhook secret: the shared word GitHub signs each delivery with (HMAC-SHA256 of the body, sent as `X-Hub-Signature-256`). Required in `[webhook]`. PERISCOPE takes a delivery only when the signature matches, compared in constant time. A post with no signature, a wrong one, another path, another method or an event PERISCOPE does not use gets a bare `404`, the same answer for all, so a stranger learns nothing.

The file must be one word of visible characters, at least 20 long, mode 0600 or 0400, owned by the user the service runs as, and not a symlink. It is read once at start, so replacing it needs a restart, and it is never logged. `check-config` reads it and only says that it is private. Make one with `openssl rand -hex 32` and paste the same word into the Secret field of the GitHub webhook.

```toml
[webhook]
listen = "127.0.0.1:8792"
secret_file = "/etc/flynnos/secrets/github-webhook"
```

### webhook.min_gap_s
<!-- gem: config-key/periscope.webhook.min_gap_s | e4b24bc58d19f329 -->

Value: whole seconds, default 30 (10 to interval_s): the closest a delivery may bring a token's next poll to its last one; the rate cap and the job budget count with it

The closest, in seconds, that a delivery may bring a token's next poll to its last one. A whole number from 10 up to the `interval_s` of the config; default 30, or `interval_s` if that is smaller. For example, with `interval_s` of 60, a token was polled 5 seconds ago and a delivery arrives: the next poll runs 25 seconds from now, not at once and not in 55 seconds. A burst of deliveries still gives one poll per gap. A token that is backing off after trouble is not hurried at all.

Every poll costs GitHub requests, and all tokens share one account's limit. The cap of 4000 requests an hour (and the budget for job lists) is counted as if every poll came `min_gap_s` apart, so webhooks can never push a config past the cap. A config that would is refused, and the message names the `min_gap_s` to use.

```toml
[webhook]
listen = "127.0.0.1:8792"
secret_file = "/etc/flynnos/secrets/github-webhook"
min_gap_s = 60
```

## See also

- [flynnos-periscope](../command/flynnos-periscope.md): the service these settings belong to, and its `check-config`
- [flynnosd.sextant](../settings/flynnosd.sextant.md): `periscope_state` is how `brief` reads what PERISCOPE saves
