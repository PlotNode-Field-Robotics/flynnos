---
id: periscope.webhook.secret_file
kind: config-key
summary: periscope config key `webhook.secret_file`
spec_hash: 722f5fd501a93c34
---

# periscope.webhook.secret_file

`[webhook] secret_file` is the absolute path of the file holding the webhook secret: the shared word GitHub signs each delivery with (HMAC-SHA256 of the body, sent as `X-Hub-Signature-256`). PERISCOPE takes a delivery only when that signature matches, compared in constant time.

```toml
[webhook]
secret_file = "/etc/flynnos/secrets/github-webhook"
```

The file is checked like a token file: one word of visible characters, at least 20 long, mode 0600 or 0400, owned by the user the service runs as, not a symlink. It is read once at start (so replacing it needs a restart) and never logged; `check-config` reads it too and says only that it is private. Make one on ARCADE with `openssl rand -hex 32`, and paste the same word into the GitHub webhook's Secret field.

Example: a post with no signature, a wrong one or one made with another secret gets a bare `404`, the same answer as a wrong path, so a stranger learns nothing.

Why: the webhook path is reachable from the internet, so the signature is its only sign-in. The secret never goes in the repository or the config file itself.
