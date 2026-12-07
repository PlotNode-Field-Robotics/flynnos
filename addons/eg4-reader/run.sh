#!/usr/bin/with-contenv bashio
# Pass the Supervisor's MQTT broker to the program through the environment,
# then run it on the add-on options. The password is never printed.
set -e

if ! bashio::services.available "mqtt"; then
    bashio::log.fatal "No MQTT broker found. Install and start the Mosquitto broker add-on."
    exit 1
fi

export EG4_MQTT_HOST="$(bashio::services mqtt host)"
export EG4_MQTT_PORT="$(bashio::services mqtt port)"
export EG4_MQTT_USER="$(bashio::services mqtt username)"
export EG4_MQTT_PASSWORD="$(bashio::services mqtt password)"

exec /usr/local/bin/eg4-reader --config /data/options.json
