# FlynnOS dashboard

`flynnos.json` is the whole dashboard in storage-mode form (the object
`lovelace/config/save` takes): five `sections` views (Overview, Power,
Batteries, Network, Systems) made only of `custom:flynnos-*` cards, using real
entity ids with defaults for this house. Nothing here is a made-up number.

## Placeholders (honest, dashed)

EcoFlow, Pump house and Gate nodes ("not linked yet"), solar forecast ("needs
forecast source", later ticket), eero clients ("eero reader not running yet"),
other systems on Systems (NUC, Solar Pi, laptops, PiKVM: need ping or the
FlynnOS export), gates on Overview. The Overview building strip uses HA areas
that have a temperature sensor, plus a configured list with one entry, Caravan
(the EG4 output feeds it today; change `buildings` and the power-flow
`load_name` when that changes).

## Deploy (Claude does this, over the websocket API; not run by CI)

1. Install and start the **FlynnOS Dashboards** app (copies the cards, fonts,
   theme). Reload themes so `flynnos-plotnode` appears.
   - Home Assistant only serves `/local/` if `/config/www` existed when it
     started. If the app's log shows it created `www/` for the first time,
     restart Home Assistant Core before step 2, then check
     `/local/flynnos/flynnos-cards.js` returns the file (not 404).
   - Themes in `/config/themes/` load only when `configuration.yaml` has
     `frontend: themes: !include_dir_merge_named themes` (new installs do).
2. Register the resource (admin websocket command):
   `{"type":"lovelace/resources/create","res_type":"module","url":"/local/flynnos/flynnos-cards.js?v=0.3.3"}`
   (list first with `lovelace/resources` and update with `lovelace/resources/update`
   when it exists).
3. Create the dashboard once:
   `{"type":"lovelace/dashboards/create","url_path":"flynnos-home","title":"FlynnOS","icon":"mdi:hexagon-multiple-outline","show_in_sidebar":true,"require_admin":false,"mode":"storage"}`
   (Home Assistant refuses a dashboard URL without a hyphen. The live dashboard is `flynnos-home`, so the cards link to `/flynnos-home/power`.)
4. Save the config: `{"type":"lovelace/config/save","url_path":"flynnos-home","config": <contents of flynnos.json>}`.
5. Optional: set the `flynnos-plotnode` theme in the owner's profile
   (`frontend/set_user_data`, key `selectedTheme`, value `{"theme":"flynnos-plotnode","dark":true}`)
   or from Profile, Theme.

To update after a card change: bump the version, restart the app (it copies the
new file), bump `?v=` via `lovelace/resources/update`, hard-refresh.
Rollback: delete the dashboard (`lovelace/dashboards/delete`) and the resource
(`lovelace/resources/delete`); the files in `/config/www/flynnos` are harmless.
