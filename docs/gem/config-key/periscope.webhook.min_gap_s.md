---
id: periscope.webhook.min_gap_s
kind: config-key
summary: periscope config key `webhook.min_gap_s`
spec_hash: e4b24bc58d19f329
---

# periscope.webhook.min_gap_s

`[webhook] min_gap_s` is the closest, in seconds, a webhook delivery may bring a token's next poll to its last one. Default 30; from 10 up to `interval_s`.

```toml
[webhook]
min_gap_s = 30
```

Example: with `interval_s = 60`, a repository was polled 5 seconds ago and a delivery arrives: the next poll runs 25 seconds from now, not now and not in 55 seconds. A burst of deliveries still gives one poll per gap. A token that is backing off after trouble is not hurried at all.

Why: every poll costs GitHub requests, and all tokens share one account's limit. The rate cap (4000 requests an hour) and the job-list budget are counted as if every poll came `min_gap_s` apart, so webhooks can never push a config past the cap; a config that would is refused with the `min_gap_s` to use.
