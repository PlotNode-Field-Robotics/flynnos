#!/usr/bin/with-contenv bashio
# shellcheck shell=bash
# Write /data/tentacle.toml from the app options, log the device key's
# fingerprint (public; Flynn accepts it in Kora), then run the Tentacle.
#
# SUPERVISOR_TOKEN comes from the container environment (with-contenv). It is
# never printed or written: the Tentacle reads it by name (token_env) and
# sends it only to http://supervisor.
set -euo pipefail

if ! bashio::config.has_value 'device_id' || ! bashio::config.has_value 'kora_url' ||
  ! bashio::config.has_value 'kora_public_key'; then
  bashio::log.fatal "Set device_id, kora_url and kora_public_key in the app options."
  exit 1
fi

device="$(bashio::config 'device_id')"
url="$(bashio::config 'kora_url')"
pub="$(bashio::config 'kora_public_key')"

umask 077
mkdir -p /data/tentacle /data/log

# Kora's CA certificate is public, not a secret. Empty: the built-in roots.
ca=""
if bashio::config.has_value 'kora_ca_cert'; then
  ca=/data/kora-ca.pem
  bashio::config 'kora_ca_cert' >"${ca}.tmp"
  if ! grep -q -- '-----BEGIN CERTIFICATE-----' "${ca}.tmp"; then
    rm -f "${ca}.tmp"
    bashio::log.fatal "kora_ca_cert is not a PEM certificate."
    exit 1
  fi
  mv -f "${ca}.tmp" "$ca"
else
  rm -f /data/kora-ca.pem
fi

/usr/local/bin/tentacle-config /etc/tentacle/tentacle.ha-app.toml /data \
  "$device" "$url" "$pub" "$ca"
/usr/local/bin/tentacle check-config --config /data/tentacle.toml

# Makes the key on first use (/data/tentacle/device.key, 0600) and prints the
# public key and its fingerprint. Neither is a secret.
key="$(/usr/local/bin/tentacle pubkey --config /data/tentacle.toml)"
fp="$(printf '%s\n' "$key" | sed -n 's/^fingerprint //p')"
bashio::log.info "Device key fingerprint: ${fp}"
bashio::log.info "Until it is accepted, Kora keeps this key waiting. On ARCADE: sudo flynnosd owner kora accept ${device} ${fp}"

exec /usr/local/bin/tentacle --config /data/tentacle.toml
