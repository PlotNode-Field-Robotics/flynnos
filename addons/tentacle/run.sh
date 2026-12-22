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

# Why FILE is not a PEM certificate (nothing when it is one): one or more
# BEGIN/END CERTIFICATE blocks, nothing else but blank lines, and base64
# between the markers that decodes. Checked here, before anything starts, so
# a bad paste stops the app with a plain reason instead of a TLS error later.
pem_problem() {
  local file=$1 line inside=0 blocks=0 body=""
  while IFS= read -r line || [ -n "$line" ]; do
    line=${line%$'\r'}
    line=${line#"${line%%[![:space:]]*}"}
    line=${line%"${line##*[![:space:]]}"}
    case "$line" in
      "") ;;
      "-----BEGIN CERTIFICATE-----")
        [ "$inside" = 0 ] || { echo "a BEGIN CERTIFICATE line comes before the previous block's END line"; return; }
        inside=1
        body=""
        ;;
      "-----END CERTIFICATE-----")
        [ "$inside" = 1 ] || { echo "an END CERTIFICATE line has no BEGIN line before it"; return; }
        [ -n "$body" ] || { echo "a certificate block is empty"; return; }
        printf '%s' "$body" | base64 -d >/dev/null 2>&1 ||
          { echo "the text between BEGIN and END CERTIFICATE is not valid base64"; return; }
        inside=0
        blocks=$((blocks + 1))
        ;;
      -----BEGIN*)
        echo "it holds '${line:0:40}', not a certificate (paste the CA certificate, never a key)"
        return
        ;;
      *)
        [ "$inside" = 1 ] || { echo "it has text outside the BEGIN/END CERTIFICATE lines"; return; }
        [[ $line =~ ^[A-Za-z0-9+/=]+$ ]] || { echo "a line between BEGIN and END CERTIFICATE is not base64"; return; }
        body+=$line
        ;;
    esac
  done <"$file"
  [ "$inside" = 0 ] || { echo "the last certificate block has no END CERTIFICATE line"; return; }
  [ "$blocks" -gt 0 ] || echo "it has no -----BEGIN CERTIFICATE----- block"
}

# Kora's CA certificate is public, not a secret. Empty: the built-in roots.
ca=""
if bashio::config.has_value 'kora_ca_cert'; then
  ca=/data/kora-ca.pem
  bashio::config 'kora_ca_cert' >"${ca}.tmp"
  why="$(pem_problem "${ca}.tmp")"
  if [ -n "$why" ]; then
    rm -f "${ca}.tmp"
    bashio::log.fatal "kora_ca_cert is not a PEM certificate: ${why}. Paste Kora's CA certificate (-----BEGIN CERTIFICATE----- ... -----END CERTIFICATE-----), or leave kora_ca_cert empty when Kora's certificate is from a public CA."
    exit 1
  fi
  mv -f "${ca}.tmp" "$ca"
else
  rm -f /data/kora-ca.pem
fi

# Peer addresses whose SSH connect-and-leave lines are dropped (this home's
# own health check). Empty: none. One address per list entry, joined by commas.
# Read from /data/options.json with jq: bashio returned nothing for a list
# option (FT-1134). See options.sh.
# shellcheck source=options.sh
. /usr/local/lib/tentacle-options.sh
ssh_sources="$(quiet_ssh_sources_csv /data/options.json)" ||
  { bashio::log.fatal "Cannot read quiet_ssh_sources from /data/options.json."; exit 1; }

# The count only, never the addresses.
bashio::log.info "quiet SSH sources: $(quiet_ssh_count "$ssh_sources")"

/usr/local/bin/tentacle-config /etc/tentacle/tentacle.ha-app.toml /data \
  "$device" "$url" "$pub" "$ca" "$ssh_sources"
/usr/local/bin/tentacle check-config --config /data/tentacle.toml

# Makes the key on first use (/data/tentacle/device.key, 0600) and prints the
# public key and its fingerprint. Neither is a secret.
key="$(/usr/local/bin/tentacle pubkey --config /data/tentacle.toml)"
fp="$(printf '%s\n' "$key" | sed -n 's/^fingerprint //p')"
bashio::log.info "Device key fingerprint: ${fp}"
bashio::log.info "Until it is accepted, Kora keeps this key waiting. On ARCADE: sudo flynnosd owner kora accept ${device} ${fp}"

# FT-1367: the app was just (re)started, by an update or by Home Assistant:
# say so for ten minutes, with an end that always comes, so the Tentacle can
# tell it from a fault. Written here, as root inside the app, in /run.
_now=$(date +%s)
printf 'tentacle-planned/1\nwho=ha-app\nwhat=ha_app\nunits=tentacle.service\nstart=%s\nend=%s\n' "$_now" "$((_now + 600))" > /run/tentacle-planned.new 2> /dev/null &&
  chmod 0644 /run/tentacle-planned.new && mv -f /run/tentacle-planned.new /run/tentacle-planned || true

exec /usr/local/bin/tentacle --config /data/tentacle.toml
