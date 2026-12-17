---
id: flynnosd.notify
kind: settings
summary: The [notify] part of the service settings: the two names that let alerts reach your phone through Home Assistant
spec_hash: 4a8c0392db74e2ce
---

# flynnosd.notify

The `[notify]` part of the service settings (`flynnosd.toml`) holds the two Home Assistant names FlynnOS needs to tell your phone about the rare things that matter. There are only two kinds of message: "something needs you" and "something is down". You would touch it when you want those alerts on an iPhone through the Home Assistant Companion app.

The path works like this: FlynnOS fires an alert event in Home Assistant (a feature of `[ha_export]`), and one Home Assistant automation turns that event into a phone notification. The message is only a count and a kind, such as "1 thing needs you" or "3 things are down". It never holds a ticket title or a target name, and it reads the same at home and away.

Be aware that today the service only reads and checks these two values. Nothing in the service yet uses them to build or send anything, so setting them has no visible effect on its own. They are kept in the settings so the phone path can use them.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.notify]`), run `flynnos check`, then `flynnos apply`. The check refuses a value that is not allowed. Because the service reads these at start, a change needs a restart: `flynnos apply --restart` does it.

## Example

```toml
[notify]
ha_service = "notify.mobile_app_example_phone"
ha_event_entity = "event.arcade_flynnos_alert"
```

## Settings

### notify.ha_service
<!-- gem: config-key/flynnosd.notify.ha_service | 22efcd1e07d56886 -->

Value: string like notify.mobile_app_example_phone, default none; the Home Assistant notify service of the iPhone's Companion app (none = the iPhone gets nothing from the HA path)

The name Home Assistant gives your phone's Companion app for notifications. The default is none, which leaves the phone path off.

It must start with `notify.mobile_app_`, followed by 1 to 48 of the letters a to z, digits and `_`. Home Assistant makes the end part from the phone's name in the Companion app. You can find the full name in Home Assistant under Developer tools, Actions, by typing `notify.mobile_app`. Any other notify service is refused, so this setting cannot be used to call anything else in Home Assistant. Keep the real name in your own settings only, never in a repository.

```toml
[notify]
ha_service = "notify.mobile_app_example_phone"
```

### notify.ha_event_entity
<!-- gem: config-key/flynnosd.notify.ha_event_entity | a91432b4725b0501 -->

Value: string, default event.arcade_flynnos_alert; the entity id of the FlynnOS alert event in Home Assistant that the iPhone automation listens to

The Home Assistant entity that carries FlynnOS's alert event, the one the phone automation listens to. The default is `event.arcade_flynnos_alert`. Change it only if you renamed that entity in Home Assistant.

It must start with `event.`, followed by 1 to 64 of the letters a to z, digits and `_`.

```toml
[notify]
ha_event_entity = "event.my_flynnos_alert"
```

## See also

- [ha_export](../settings/flynnosd.ha_export.md): the part that fires the alert event in Home Assistant
