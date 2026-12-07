#!/usr/bin/env bash
# Preview smoke test: ask a running preview service (flynnos-previewd) for a PDF
# preview and for the jail probe, the way flynnosd does, and check the answers.
#
# On ARCADE, after `sudo flynnosd install` (which installs and checks the units
# and libpdfium), run as your normal user:
#   scripts/arcade-preview-smoke.sh --unit
# That asks the real socket-activated unit (/run/flynnos-preview/preview.sock)
# as the flynnosd service user (the only group allowed on the socket), and also
# checks the unit's sandbox settings with systemctl.
#
# CI runs it against a service started by hand:
#   arcade-preview-smoke.sh --socket PATH --client PATH/flynnos-previewd
#
# Needs only bash, printf, grep and sed (no jq): the answers are compact JSON.
set -euo pipefail

socket=/run/flynnos-preview/preview.sock
client=/usr/local/bin/flynnos-previewd
unit=0
as_user=""
while [ $# -gt 0 ]; do
  case "$1" in
    --socket) socket=$2; shift 2 ;;
    --client) client=$2; shift 2 ;;
    --unit) unit=1; as_user=${AS_USER:-flynnos}; shift ;;
    *) echo "usage: $0 [--unit] [--socket PATH] [--client PATH]" >&2; exit 2 ;;
  esac
done

fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 0755 "$work"

# A one-page 200 x 100 pt PDF saying "Hello FlynnOS", xref offsets exact.
objs=(
  "<< /Type /Catalog /Pages 2 0 R >>"
  "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"
  "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
  "<< /Length 44 >>
stream
BT /F1 18 Tf 10 40 Td (Hello FlynnOS) Tj ET
endstream"
  "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"
)
pdf="%PDF-1.4
"
offs=()
for i in "${!objs[@]}"; do
  offs+=("${#pdf}")
  pdf+="$((i + 1)) 0 obj
${objs[$i]}
endobj
"
done
xref=${#pdf}
pdf+="xref
0 $((${#objs[@]} + 1))
"
pdf+=$(printf '0000000000 65535 f \n')$'\n'
for o in "${offs[@]}"; do pdf+=$(printf '%010d 00000 n \n' "$o")$'\n'; done
pdf+="trailer
<< /Size $((${#objs[@]} + 1)) /Root 1 0 R >>
startxref
$xref
%%EOF
"
printf '%s' "$pdf" > "$work/hello.pdf"
printf 'x' > "$work/probe.bin"
chmod 0644 "$work/hello.pdf" "$work/probe.bin"

ask() { # FILE MEDIA
  if [ -n "$as_user" ]; then
    sudo -u "$as_user" "$client" --ask "$socket" "$1" "$2"
  else
    "$client" --ask "$socket" "$1" "$2"
  fi
}

if [ "$unit" = 1 ]; then
  systemctl is-active --quiet flynnos-preview.socket || fail "flynnos-preview.socket is not active"
  props=$(systemctl show flynnos-preview.service -p DynamicUser -p PrivateNetwork -p ProtectSystem \
    -p ProtectHome -p PrivateTmp -p NoNewPrivileges -p RestrictNamespaces -p PrivateUsers -p MemoryMax -p TasksMax)
  for want in DynamicUser=yes PrivateNetwork=yes ProtectSystem=strict ProtectHome=yes PrivateTmp=yes \
    NoNewPrivileges=yes PrivateUsers=yes; do
    printf '%s\n' "$props" | grep -qx "$want" || fail "unit: expected $want, got: $(printf '%s' "$props" | tr '\n' ' ')"
  done
  ok "unit sandbox settings"
fi

out=$(ask "$work/hello.pdf" application/pdf) || fail "PDF preview failed: $out"
echo "$out"
case "$out" in *'"kind":"pdf"'*) ;; *) fail "not a PDF preview (is libpdfium installed? $out)" ;; esac
case "$out" in *'"pages":1'*) ;; *) fail "page count" ;; esac
case "$out" in *'"width":256'*'"height":128'* | *'"height":128'*'"width":256'*) ;; *) fail "thumbnail size" ;; esac
case "$out" in *'Hello FlynnOS'*) ;; *) fail "text" ;; esac
case "$out" in *'"seccomp":"allowlist"'*) ;; *) fail "jail report" ;; esac
ok "PDF preview through the service (page count, 256x128 thumbnail, text, jailed)"

out=$(ask "$work/probe.bin" application/x-flynnos-jail-probe) || fail "probe failed: $out"
probe=$(printf '%s' "$out" | sed -n 's/.*"probe":{\([^}]*\)}.*/\1/p')
[ -n "$probe" ] || fail "no probe answer: $out"
case "$probe" in *true*) fail "the jail let something through: $probe" ;; esac
ok "jail probe: everything refused ($(printf '%s' "$out" | sed -n 's/.*"landlock":"\([a-z]*\)".*/landlock \1/p'))"
echo "PASS"
