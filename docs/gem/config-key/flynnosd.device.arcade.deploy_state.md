---
id: flynnosd.device[].arcade.deploy_state
kind: config-key
summary: flynnosd config key `device[].arcade.deploy_state`
spec_hash: 50d5805fc0c97e19
---

# flynnosd.device[].arcade.deploy_state

`[device.arcade] deploy_state` is the file a deploy writes when it finishes: the build's commit and build time, as `<sha> <epoch>`. `arcade.deploy.status` reads it for the installed build, and its modified time is the last deploy.

```toml
deploy_state = "/usr/local/share/flynnos/arcade-build"
```

An absolute path, default `/usr/local/share/flynnos/arcade-build` (where `scripts/arcade-update.sh` writes it). No file means no deploy was recorded on this box.
