---
id: flynnosd.device[].arcade.bin_dir
kind: config-key
summary: flynnosd config key `device[].arcade.bin_dir`
spec_hash: f4269baf81f8a810
---

# flynnosd.device[].arcade.bin_dir

`[device.arcade] bin_dir` is where a deploy (`scripts/arcade-update.sh`) installs the binaries and keeps the previous ones as `<name>.prev`. `arcade.deploy.status` looks here to say whether a rollback is ready and whether the running flynnosd is the installed file.

```toml
bin_dir = "/usr/local/bin"
```

An absolute path, default `/usr/local/bin`.
