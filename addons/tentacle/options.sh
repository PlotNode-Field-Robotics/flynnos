# shellcheck shell=bash
# Reads the list option `quiet_ssh_sources` straight from the options file the
# Supervisor writes (/data/options.json). Sourced by run.sh; the testbench
# sources the same file (ci/ha-testbench/tentacle/test-options.sh).
#
# Why not bashio: on HA OS 18 with bashio, has_value and `config 'x[]'` returned
# nothing for this list option, so the app started with 0 quiet sources while
# the Supervisor held the address (FT-1134). jq on the file has no such gap.
# The other options (device_id, kora_url, kora_public_key, kora_ca_cert) are
# plain strings and still read through bashio.

# Prints the non-empty string entries of .quiet_ssh_sources joined by commas.
# Empty list, missing key, missing file: prints nothing. Unreadable JSON: jq's
# error and a non-zero status (run.sh stops on it).
quiet_ssh_sources_csv() {
  local file=${1:-/data/options.json}
  [ -e "$file" ] || return 0
  jq -r '[.quiet_ssh_sources[]? | select(type == "string" and length > 0)] | join(",")' "$file"
}

# Prints how many entries a comma-joined list holds (0 for an empty one).
# Never prints an address.
quiet_ssh_count() {
  if [ -z "${1:-}" ]; then echo 0; else printf '%s' "$1" | awk -F, '{print NF}'; fi
}
