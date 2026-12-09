#!/usr/bin/env bash
# Write the systemd drop-in that lets flynnos-copy.service reach GitHub.
#
# The unit denies every address except localhost (IPAddressDeny=any). This
# script adds, in /etc/systemd/system/flynnos-copy.service.d/github-egress.conf:
#   - GitHub's `git` address ranges, from the published meta API, and
#   - the DNS servers you name (--dns ADDR, repeatable, or one address per line
#     in /etc/flynnos/copy-egress.dns). It never reads /etc/resolv.conf: a DHCP
#     server could put any host there, and an allowed address is open on every
#     port. With a loopback stub resolver (systemd-resolved's 127.0.0.53) no DNS
#     entry is needed at all, because localhost is already allowed.
# Nothing goes into the repo: the drop-in lives only on the machine.
#
# Every range is checked before it is written: public unicast only, IPv4
# prefixes /16 or longer, IPv6 inside 2000::/3 with /24 or longer. Private,
# loopback, link-local, CGNAT, multicast and "all addresses" entries are refused
# and nothing is written.
#
# Installed root-owned 0755 as /usr/local/sbin/flynnos-copy-egress and run by
# flynnos-copy-egress.timer (weekly, as root). The copy user cannot write it.
#   flynnos-copy-egress                  # write the drop-in
#   flynnos-copy-egress --dry-run        # print it, write nothing
#   flynnos-copy-egress --from FILE      # use a saved meta.json
#
# Needs: curl, jq, systemctl. Environment (optional): DROPIN, META_URL,
# DNS_FILE (default /etc/flynnos/copy-egress.dns), NO_RELOAD=1.
set -euo pipefail

DROPIN=${DROPIN:-/etc/systemd/system/flynnos-copy.service.d/github-egress.conf}
META_URL=${META_URL:-https://api.github.com/meta}
DNS_FILE=${DNS_FILE:-/etc/flynnos/copy-egress.dns}
dry=0
from=""
dns_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) dry=1 ;;
    --from) from=${2:?--from needs a file}; shift ;;
    --dns) dns_args+=("${2:?--dns needs an address}"); shift ;;
    *) echo "usage: $0 [--dry-run] [--from meta.json] [--dns ADDR]..." >&2; exit 2 ;;
  esac
  shift
done
die() { echo "error: $*" >&2; exit 1; }

# --- address checks -------------------------------------------------------
# v4_ok A.B.C.D: a public unicast address (none of 0/8, 10/8, 100.64/10,
# 127/8, 169.254/16, 172.16/12, 192.168/16, multicast and above).
v4_octets() { # sets o1..o4 or fails
  local ip=$1
  [[ "$ip" =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
  o1=$((10#${BASH_REMATCH[1]})); o2=$((10#${BASH_REMATCH[2]}))
  o3=$((10#${BASH_REMATCH[3]})); o4=$((10#${BASH_REMATCH[4]}))
  [ "$o1" -le 255 ] && [ "$o2" -le 255 ] && [ "$o3" -le 255 ] && [ "$o4" -le 255 ]
}
v4_public() {
  v4_octets "$1" || return 1
  [ "$o1" -ne 0 ] && [ "$o1" -ne 10 ] && [ "$o1" -ne 127 ] && [ "$o1" -lt 224 ] || return 1
  [ "$o1" -eq 169 ] && [ "$o2" -eq 254 ] && return 1
  [ "$o1" -eq 172 ] && [ "$o2" -ge 16 ] && [ "$o2" -le 31 ] && return 1
  [ "$o1" -eq 192 ] && [ "$o2" -eq 168 ] && return 1
  [ "$o1" -eq 100 ] && [ "$o2" -ge 64 ] && [ "$o2" -le 127 ] && return 1
  return 0
}
# v6_public ADDR: textual IPv6 in 2000::/3 (global unicast). That alone drops
# ::, ::1, ::ffff:x (mapped v4), fc00::/7, fe80::/10 and ff00::/8.
v6_public() {
  local ip=$1 first
  [[ "$ip" =~ ^[0-9a-fA-F:]+$ ]] || return 1
  [[ "$ip" == *:* ]] || return 1
  [[ "$ip" != *:::* ]] || return 1
  first=${ip%%:*}
  [ -n "$first" ] && [ "${#first}" -le 4 ] || return 1
  local v=$((16#$first))
  [ "$v" -ge $((16#2000)) ] && [ "$v" -le $((16#3fff)) ]
}
# cidr_ok A/P: public, IPv4 prefix 16..32, IPv6 prefix 24..128.
cidr_ok() {
  local a=${1%/*} p=${1#*/}
  [[ "$1" == */* ]] && [[ "$p" =~ ^[0-9]{1,3}$ ]] || return 1
  p=$((10#$p))
  if [[ "$a" == *:* ]]; then
    v6_public "$a" && [ "$p" -ge 24 ] && [ "$p" -le 128 ]
  else
    v4_public "$a" && [ "$p" -ge 16 ] && [ "$p" -le 32 ]
  fi
}
# dns_ok ADDR: a single host; private (a LAN resolver) is fine, "any" is not.
dns_ok() {
  local a=$1
  if [[ "$a" == *:* ]]; then
    [[ "$a" =~ ^[0-9a-fA-F:]+$ ]] || return 1
    [[ "$a" != *:::* ]] || return 1
    # not :: , not ::1 (loopback needs no entry), not multicast
    case "$a" in :: | ::1 | [fF][fF]*) return 1 ;; esac
    [[ "$a" =~ [1-9a-fA-F] ]]
  else
    v4_octets "$a" || return 1
    [ "$o1" -ne 0 ] && [ "$o1" -ne 127 ] && [ "$o1" -lt 224 ]
  fi
}

command -v jq > /dev/null || die "jq is required (apt install jq)"
[ "$dry" = 1 ] || [ "$(id -u)" -eq 0 ] || die "run as root (it writes under /etc/systemd/system)"

if [ -n "$from" ]; then
  json=$(cat -- "$from")
else
  command -v curl > /dev/null || die "curl is required"
  json=$(curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL --retry 3 --max-time 30 "$META_URL")
fi
printf '%s' "$json" | jq -e '(.git | type == "array") and (.git | all(type == "string" and length > 0))' > /dev/null \
  || die "the meta data has no usable git list"
ranges=$(printf '%s' "$json" | jq -r '.git[]')

list=""
n4=0
total=0
while IFS= read -r r; do
  cidr_ok "$r" || die "refused an entry in the meta data's git list (not a public range of a safe size)"
  case "$r" in *:*) ;; *) n4=$((n4 + 1)) ;; esac
  total=$((total + 1))
  list="$list $r"
done <<< "$ranges"
[ "$n4" -ge 1 ] || die "the meta data has no IPv4 git ranges; leaving the drop-in as it is"
[ "$total" -le 200 ] || die "the meta data has more than 200 git ranges; refusing"

# DNS servers: the flags, else the root-owned file. Never resolv.conf.
dns_list=("${dns_args[@]}")
if [ "${#dns_list[@]}" -eq 0 ] && [ -f "$DNS_FILE" ]; then
  if [ "$dry" != 1 ]; then
    [ "$(stat -c %u "$DNS_FILE")" -eq 0 ] || die "$DNS_FILE is not owned by root"
    perm=$(stat -c %a "$DNS_FILE")
    [ $((8#$perm & 8#022)) -eq 0 ] || die "$DNS_FILE is writable by group or others"
  fi
  while IFS= read -r l; do
    l=${l%%#*}; l=${l//[[:space:]]/}
    [ -z "$l" ] || dns_list+=("$l")
  done < "$DNS_FILE"
fi
dns=""
for a in "${dns_list[@]}"; do
  dns_ok "$a" || die "refused a DNS address (not a single usable host)"
  echo "dns server allowed: $a" >&2
  dns="$dns $a"
done

body=$(printf '%s\n' \
  '# Written by flynnos-copy-egress. Do not edit; run it again.' \
  '[Service]' \
  "IPAddressAllow=${list# }${dns}")

echo "github ranges allowed: $total (IPv4: $n4)" >&2
if [ "$dry" = 1 ]; then
  printf '%s\n' "$body"
  exit 0
fi
if [ -f "$DROPIN" ] && [ "$(cat "$DROPIN")" = "$body" ]; then
  echo "unchanged"
  exit 0
fi
install -d -m 0755 "$(dirname "$DROPIN")"
tmp=$(mktemp "$DROPIN.XXXXXX")
trap 'rm -f "$tmp"' EXIT
printf '%s\n' "$body" > "$tmp"
chmod 0644 "$tmp"
mv -f "$tmp" "$DROPIN"
[ "${NO_RELOAD:-0}" = 1 ] || systemctl daemon-reload
echo "written"
