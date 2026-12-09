#!/usr/bin/with-contenv bashio
# Pass the Supervisor's MQTT broker to the program through the environment, do
# the one-time login if the login options are set, then run the service.
# The MQTT password, the eero code and the session token are never printed.
set -e

if ! bashio::services.available "mqtt"; then
    bashio::log.fatal "No MQTT broker found. Install and start the Mosquitto broker add-on."
    exit 1
fi

export EERO_MQTT_HOST="$(bashio::services mqtt host)"
export EERO_MQTT_PORT="$(bashio::services mqtt port)"
export EERO_MQTT_USER="$(bashio::services mqtt username)"
export EERO_MQTT_PASSWORD="$(bashio::services mqtt password)"
# The session token lives only here, in the add-on's private /data (0600).
export EERO_SESSION_FILE=/data/eero-session

umask 077

# login_identity / login_code -> one word on stdout (none, waiting, code_sent,
# logged_in, failed); the program's own messages go to the log.
step="$(/usr/local/bin/eero-reader login-step --config /data/options.json || echo failed)"
case "${step}" in
    code_sent)
        bashio::log.notice "Next: paste the code eero sent into login_code, save, and restart this add-on."
        ;;
    logged_in)
        # used up: clear both so nothing lingers in the options
        bashio::addon.option 'login_code' || bashio::log.warning "Could not clear login_code; clear it by hand."
        bashio::addon.option 'login_identity' || bashio::log.warning "Could not clear login_identity; clear it by hand."
        ;;
    failed)
        bashio::addon.option 'login_code' || bashio::log.warning "Could not clear login_code; clear it by hand."
        ;;
esac

exec /usr/local/bin/eero-reader run --config /data/options.json
