#!/usr/bin/env bash
# Write the systemd drop-in that lets flynnos-copy.service reach GitHub.
#
# The unit denies every address except localhost (IPAddressDeny=any). This
# script adds, in /etc/systemd/system/flynnos-copy.service.d/github-egress.conf:
#   - GitHub's `git` address ranges, from the published meta API, and
#   - this machine's DNS servers (so github.com resolves), when they are not
#     loopback addresses.
# Nothing goes into the repo: the drop-in lives only on the machine.
#
# Run as root, at install and then about weekly (GitHub changes its ranges):
#   sudo scripts/flynnos-copy-egress.sh
#   sudo scripts/flynnos-copy-egress.sh --dry-run     # print, write nothing
#   sudo scripts/flynnos-copy-egress.sh --from FILE   # use a saved meta.json
#
# Needs: curl, jq, systemctl. Environment (optional): DROPIN, META_URL,
# RESOLV (default /etc/resolv.conf), NO_RELOAD=1 (skip daemon-reload).
set -euo pipefail

DROPIN=${DROPIN:-/etc/systemd/system/flynnos-copy.service.d/github-egress.conf}
META_URL=${META_URL:-https://api.github.com/meta}
RESOLV=${RESOLV:-/etc/resolv.conf}
dry=0
from=""
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) dry=1 ;;
    --from) from=${2:?--from needs a file}; shift ;;
    *) echo "usage: $0 [--dry-run] [--from meta.json]" >&2; exit 2 ;;
  esac
  shift
done
die() { echo "error: $*" >&2; exit 1; }
command -v jq > /dev/null || die "jq is required (apt install jq)"
[ "$dry" = 1 ] || [ "$(id -u)" -eq 0 ] || die "run as root (it writes under /etc/systemd/system)"

if [ -n "$from" ]; then
  json=$(cat -- "$from")
else
  command -v curl > /dev/null || die "curl is required"
  json=$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL --retry 3 --max-time 30 "$META_URL")
fi
ranges=$(printf '%s' "$json" | jq -r '.git[]?') || die "the meta data is not JSON"

# Only CIDR blocks of hex digits, dots and colons go into the file.
cidr='^[0-9a-fA-F:.]+/[0-9]{1,3}$'
addr='^[0-9a-fA-F:.]+$'
list=""
n4=0
total=0
while IFS= read -r r; do
  [ -n "$r" ] || continue
  [[ "$r" =~ $cidr ]] || die "unexpected entry in the meta data's git list"
  case "$r" in *:*) ;; *) n4=$((n4 + 1)) ;; esac
  total=$((total + 1))
  list="$list $r"
done <<< "$ranges"
[ "$n4" -ge 1 ] || die "the meta data has no IPv4 git ranges; leaving the drop-in as it is"
[ "$total" -le 200 ] || die "the meta data has more than 200 git ranges; refusing"

dns=""
if [ -r "$RESOLV" ]; then
  while read -r k v _; do
    [ "$k" = nameserver ] || continue
    [[ "$v" =~ $addr ]] || continue
    case "$v" in 127.* | ::1) continue ;; esac # localhost is already allowed
    dns="$dns $v"
  done < "$RESOLV"
fi

body=$(printf '%s\n' \
  '# Written by scripts/flynnos-copy-egress.sh. Do not edit; run the script again.' \
  '[Service]' \
  "IPAddressAllow=${list# }${dns}")

if [ "$dry" = 1 ]; then
  printf '%s\n' "$body"
  exit 0
fi
if [ -f "$DROPIN" ] && [ "$(cat "$DROPIN")" = "$body" ]; then
  echo "unchanged ($total ranges)"
  exit 0
fi
install -d -m 0755 "$(dirname "$DROPIN")"
tmp=$(mktemp "$DROPIN.XXXXXX")
trap 'rm -f "$tmp"' EXIT
printf '%s\n' "$body" > "$tmp"
chmod 0644 "$tmp"
mv -f "$tmp" "$DROPIN"
[ "${NO_RELOAD:-0}" = 1 ] || systemctl daemon-reload
echo "written ($total ranges)"
