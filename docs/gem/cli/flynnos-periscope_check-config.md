---
id: flynnos-periscope check-config
kind: cli
summary: flynnos-periscope check-config --config FILE
spec_hash: 2147488a6fa9902d
---

# flynnos-periscope check-config

Checks PERISCOPE's config file before you start the service: every key known, the interval in range, absolute paths, repository and team names valid, no more than 4000 requests an hour (repositories x 5 x polls an hour), and the token file (opened without following a symlink) private (mode 0600 or 0400) and owned by the user running it. It prints one summary line and never the token.

```
flynnos-periscope check-config --config /etc/flynnos/periscope.toml
sudo -u flynnos-periscope flynnos-periscope check-config --config /etc/flynnos/periscope.toml
```

Exit 1 with the reason when something is wrong. Run it as the service's own user, since the token file must belong to that user.
