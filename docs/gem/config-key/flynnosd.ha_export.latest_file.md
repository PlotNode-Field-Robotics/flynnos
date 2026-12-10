---
id: flynnosd.ha_export.latest_file
kind: config-key
summary: flynnosd config key `ha_export.latest_file`
spec_hash: 4ebe56126ae257f4
---

# flynnosd.ha_export.latest_file

The path of a small file that names the newest signed FlynnOS build, so the update entity in Home Assistant can show installed against latest. It needs `install_unit`; alone it is refused.

Example:

```toml
[ha_export]
install_unit = "flynnos-update.service"
latest_file = "/var/lib/flynnos/arcade-latest"
```

The file holds one line in the same form the update script leaves for the installed build: a commit hash and the build time as a Unix timestamp, like `abc1234def 1700000000`. Only the first seven characters of the hash are shown. Whatever checks for the newest signed build writes it; FlynnOS only reads it.

With no file, or one that cannot be read, the latest version is **unknown**: the entity says so, offers no Install, and never claims to be up to date on a guess. A build that is not newer than the installed one (by build time) is not offered either, because the updater refuses a downgrade.

Why: The Install button should appear only when there is really something to install, and say which build it would put on.
