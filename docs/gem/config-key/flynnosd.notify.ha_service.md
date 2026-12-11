---
id: flynnosd.notify.ha_service
kind: config-key
summary: flynnosd config key `notify.ha_service`
spec_hash: 22efcd1e07d56886
---

# flynnosd.notify.ha_service

The name Home Assistant gives your phone's Companion app for notifications. FlynnOS uses it to build the one Home Assistant automation that sends "1 thing needs you" and "1 thing is down" to the phone. Leave it out and the phone path is off.

Example:

```toml
[notify]
ha_service = "notify.mobile_app_example_phone"
```

It must start with `notify.mobile_app_`, then letters a to z, digits and `_` (up to 48). Home Assistant makes the part after the prefix from the phone's name in the Companion app; find it in Home Assistant under Developer tools, Actions, by typing `notify.mobile_app`. Other notify services are refused, so this key cannot be used to call anything else in Home Assistant. Keep the real name in your own config only, never in the repository.

The message is a count and a kind only, never a name or a title, and it is the same at home and away.

Why: The phone's name is yours, not the code's, so it lives in config. The generic text keeps a lock screen from telling anyone anything private.
