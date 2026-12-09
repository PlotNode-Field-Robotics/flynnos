#!/usr/bin/env bash
# Tests for scripts/flynnos-copy-egress.sh: hostile entries are refused, good
# ones pass, DNS comes only from --dns or the file. Run from the repo root:
#   bash scripts/tests/flynnos-copy-egress-test.sh
set -uo pipefail
S=scripts/flynnos-copy-egress.sh
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
fail=0
meta() { printf '{"git":%s}\n' "$1" > "$w/m.json"; }
ok()   { bash "$S" --dry-run --from "$w/m.json" "${@}" > "$w/out" 2> "$w/err"; }

meta '["192.30.252.0/22","185.199.108.0/22","2a0a:a440::/29","2606:50c0::/32"]'
ok || { echo "FAIL: a good list was refused"; cat "$w/err"; fail=1; }
grep -qx 'IPAddressAllow=192.30.252.0/22 185.199.108.0/22 2a0a:a440::/29 2606:50c0::/32' "$w/out" \
  || { echo "FAIL: good list output"; fail=1; }

hostile=(0.0.0.0/0 ::/0 10.0.0.0/8 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 172.16.0.0/16 172.31.0.0/16
  192.168.0.0/16 100.64.0.0/10 100.64.0.0/16 0.0.0.0/16 1.0.0.0/8 140.82.112.0/15 224.0.0.0/16 240.0.0.0/16
  fc00::/7 fd00::/32 fe80::/10 fe80::/32 ff00::/8 ff02::/32 ::1/128 ::ffff:10.0.0.1/128 2000::/3 2a00::/16
  140.82.112.0 140.82.112.0/33 999.1.1.1/24 1.2.3/24 'x;y/24' 140.82.112.0/abc '' )
for h in "${hostile[@]}"; do
  meta "[\"192.30.252.0/22\",\"$h\"]"
  if ok; then echo "FAIL: accepted hostile entry '$h'"; fail=1; fi
done
# an otherwise good list with no IPv4 range, and an empty one
meta '["2a0a:a440::/29"]'; ok && { echo "FAIL: no IPv4 range accepted"; fail=1; }
meta '[]'; ok && { echo "FAIL: empty list accepted"; fail=1; }

# DNS: flags only; any-address, unspecified and multicast are refused; every
# address added is printed; resolv.conf is never read.
meta '["192.30.252.0/22"]'
ok --dns 192.0.2.53 || { echo "FAIL: --dns 192.0.2.53 refused"; fail=1; }
grep -q 'dns server allowed: 192.0.2.53' "$w/err" || { echo "FAIL: DNS address not printed"; fail=1; }
grep -qx 'IPAddressAllow=192.30.252.0/22 192.0.2.53' "$w/out" || { echo "FAIL: DNS not in the drop-in"; fail=1; }
for d in 0.0.0.0 :: 224.0.0.1 ff02::1 127.0.0.1 ::1 999.0.0.1 'a b' ''; do
  if ok --dns "$d"; then echo "FAIL: accepted DNS '$d'"; fail=1; fi
done
printf 'nameserver 198.51.100.7\n' > "$w/resolv.conf"
if ok && grep -q '198.51.100.7' "$w/out"; then echo "FAIL: resolv.conf was used"; fail=1; fi
printf '# lan resolver\n192.0.2.9\n' > "$w/dns"
DNS_FILE="$w/dns" ok || { echo "FAIL: DNS_FILE refused"; fail=1; }
grep -q '192.0.2.9' "$w/out" || { echo "FAIL: DNS_FILE ignored"; fail=1; }

[ "$fail" = 0 ] && echo "egress script tests: ok"
exit "$fail"
