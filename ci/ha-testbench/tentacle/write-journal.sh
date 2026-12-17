#!/bin/bash
# Turn one export-format fixture into a .journal file (FT-821 H4).
#
#   write-journal.sh FIXTURE DIR NAME
#
# Fills in @REALTIME@ (now), @MONOTONIC@ and @BOOT@ (this runner's), runs
# systemd-journal-remote on it in a scratch folder, then moves the result to
# DIR/NAME.journal in one rename, so a `journalctl --follow` reading DIR sees a
# whole file appear.
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: write-journal.sh FIXTURE DIR NAME" >&2; exit 2; }
fixture=$1 dir=$2 name=$3
remote=/usr/lib/systemd/systemd-journal-remote
[ -x "$remote" ] || remote=/lib/systemd/systemd-journal-remote
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
rt="$(date +%s%6N)"
mono="$(awk '{printf "%d", $1 * 1000000}' /proc/uptime)"
boot="$(tr -d '-' </proc/sys/kernel/random/boot_id)"
sed -e "s/@REALTIME@/${rt}/" -e "s/@MONOTONIC@/${mono}/" -e "s/@BOOT@/${boot}/" "$fixture" >"$tmp/in.export"
"$remote" --split-mode=none --output="$tmp/out.journal" "$tmp/in.export"
mkdir -p "$dir"
chmod 0644 "$tmp/out.journal"
mv "$tmp/out.journal" "$dir/.${name}.tmp"
mv "$dir/.${name}.tmp" "$dir/${name}.journal"
echo "wrote $dir/${name}.journal ($(stat -c %s "$dir/${name}.journal") bytes, realtime ${rt})"
