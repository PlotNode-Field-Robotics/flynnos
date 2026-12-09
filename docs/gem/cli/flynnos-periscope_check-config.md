---
id: flynnos-periscope check-config
kind: cli
summary: flynnos-periscope check-config --config FILE
spec_hash: 383b46371a8b1e54
---

# flynnos-periscope check-config

Checks PERISCOPE's config file before you start the service: every key known, the interval in range, absolute paths, repository and team names valid, every repository covered by exactly one token (its owner's `[[tokens]]` entry, else the top-level `token_file`), every token used, no more than 4000 requests an hour in all (every repository x 5 x polls an hour, all tokens together, since they share the account's limit), and every token file (opened without following a symlink) private (mode 0600 or 0400) and owned by the user running it. It prints one summary line naming the owners whose tokens it checked, and never a token. An error about a token file names that token's owner.

```
flynnos-periscope check-config --config /etc/flynnos/periscope.toml
sudo -u flynnos-periscope flynnos-periscope check-config --config /etc/flynnos/periscope.toml
```

With two owners (see `flynnos-periscope run` for the config):

```
ok: 3 repositories, every 60s, state in /var/lib/flynnos-periscope; 2 token files (example-org, example-user), each private
```

Exit 1 with the reason when something is wrong, for example `owner example-user: the token file must be mode 0600 or 0400 (it is 0644)` or `repos: example-user/tool has no token`. Run it as the service's own user, since every token file must belong to that user.
