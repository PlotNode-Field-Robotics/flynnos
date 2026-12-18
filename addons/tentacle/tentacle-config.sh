#!/bin/bash
# Write DIR/tentacle.toml and DIR/kora.pub for the Tentacle HA app.
#
#   tentacle-config TEMPLATE DIR DEVICE KORA_URL KORA_PUBLIC_KEY [CA_FILE [SSH_SOURCES]]
#
# TEMPLATE is crates/tentacle/dist/ha-app/tentacle.ha-app.toml (copied into the
# image), so the app runs the same settings the crate ships and tests. Only
# five lines change: device, kora.url, kora.public_key_file, kora.ca_file
# (dropped when CA_FILE is empty, so the built-in roots are used) and
# collectors.journal.quiet_ssh_sources (SSH_SOURCES, comma separated). Every value
# is checked against a strict pattern first, so none can break out of its TOML
# string. The image build runs this once on synthetic values and then
# `tentacle check-config` on the result.
set -euo pipefail

die() {
  echo "tentacle-config: $*" >&2
  exit 2
}

[ $# -ge 5 ] && [ $# -le 7 ] || die "usage: tentacle-config TEMPLATE DIR DEVICE KORA_URL KORA_PUBLIC_KEY [CA_FILE [SSH_SOURCES]]"
template=$1
dir=$2
device=$3
url=$4
pub=$5
ca=${6:-}
# Peer addresses (comma separated) whose SSH connect-and-leave lines are
# dropped: this home's own health check (FT-1134). Empty: none.
ssh_sources=${7:-}

# The same patterns as the schema in config.yaml.
re_device='^DV-[0-9]{1,6}$'
re_url='^https://[A-Za-z0-9.-]{1,253}(:[0-9]{1,5})?(/[A-Za-z0-9._~/-]{0,200})?$'
re_pub='^[0-9a-f]{64}$'
re_src='^[0-9A-Fa-f:.*]{1,64}$'
re_path='^/[A-Za-z0-9._/-]{1,200}$'

[ -f "$template" ] || die "no template at $template"
[[ $dir =~ $re_path ]] || die "DIR must be an absolute path"
[[ $device =~ $re_device ]] || die "device_id must look like DV-6"
[[ $url =~ $re_url ]] || die "kora_url must be https://host[:port][/path]"
[[ $pub =~ $re_pub ]] || die "kora_public_key must be 64 lower-case hex characters"
[ -z "$ca" ] || [[ $ca =~ $re_path ]] || die "CA_FILE must be an absolute path"

src_list=""
if [ -n "$ssh_sources" ]; then
  IFS=',' read -ra srcs <<<"$ssh_sources"
  for src in "${srcs[@]}"; do
    [[ $src =~ $re_src ]] || die "an SSH source must be an address (digits, hex, '.', ':', '*'), got a bad entry"
    src_list+="${src_list:+, }\"${src}\""
  done
fi

# Each line we replace must be in the template exactly once.
for key in device url public_key_file ca_file quiet_ssh_sources; do
  n=$(grep -c "^${key} = " "$template" || true)
  [ "$n" = 1 ] || die "template has ${n} '${key} =' lines, expected 1"
done
grep -qx 'platform = "ha_app"' "$template" || die "template is not the ha_app profile"

if [ -n "$ca" ]; then
  ca_edit="s|^ca_file = .*|ca_file = \"${ca}\"|"
else
  ca_edit='/^ca_file = /d'
fi

tmp="${dir}/tentacle.toml.tmp"
sed -e "s|^device = .*|device = \"${device}\"|" \
  -e "s|^url = .*|url = \"${url}\"|" \
  -e "s|^public_key_file = .*|public_key_file = \"${dir}/kora.pub\"|" \
  -e "$ca_edit" \
  -e "s|^quiet_ssh_sources = .*|quiet_ssh_sources = [${src_list}]|" \
  "$template" >"$tmp"

grep -qxF "device = \"${device}\"" "$tmp" || die "device line not written"
grep -qxF "url = \"${url}\"" "$tmp" || die "url line not written"
printf '%s\n' "$pub" >"${dir}/kora.pub.tmp"
mv -f "${dir}/kora.pub.tmp" "${dir}/kora.pub"
mv -f "$tmp" "${dir}/tentacle.toml"
