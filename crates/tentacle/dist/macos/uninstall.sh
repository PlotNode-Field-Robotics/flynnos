#!/bin/bash
# Remove the Tentacle from a Mac (FT-821 M6).
#
#   sudo bash uninstall.sh [--purge]
#
# Stops and removes both LaunchDaemons (org.flynnos.tentacle and
# org.flynnos.tentacle-oslog), their newsyslog entry and the binary in
# /usr/local/libexec/flynnos/. It keeps the config (/etc/tentacle), the
# device key and spool (/var/db/tentacle), the unified-log file
# (/var/db/tentacle-oslog), the logs and the _tentacle user,
# so a later install.sh picks up the same key and Kora needs no new accept.
#
# --purge also deletes those folders (the device key with them: a new
# install then makes a new key to accept) and the _tentacle user and group.
# It cannot be undone.
set -euo pipefail

LIBEXEC=/usr/local/libexec/flynnos
DAEMONS=/Library/LaunchDaemons
USER_NAME=_tentacle

die() {
  echo "uninstall.sh: $*" >&2
  exit 1
}

purge=0
case "${1:-}" in
  "") ;;
  --purge) purge=1 ;;
  *)
    echo "usage: sudo bash uninstall.sh [--purge]" >&2
    exit 2
    ;;
esac
[ "$(id -u)" -eq 0 ] || die "run as root (sudo bash uninstall.sh)"
[ "$(uname -s)" = Darwin ] || die "this is the macOS uninstaller"

# The Tentacle first, then the log job that feeds it.
for label in org.flynnos.tentacle org.flynnos.tentacle-oslog; do
  if launchctl print "system/$label" > /dev/null 2>&1; then
    launchctl bootout "system/$label" 2> /dev/null || true
    for _ in $(seq 1 50); do
      launchctl print "system/$label" > /dev/null 2>&1 || break
      sleep 0.2
    done
    echo "$label: stopped"
  fi
  rm -f "$DAEMONS/$label.plist"
done
rm -f "$LIBEXEC/tentacle" "$LIBEXEC/tentacle.new" "$LIBEXEC/tentacle-oslog.prev.plist"
rmdir "$LIBEXEC" 2> /dev/null || true
rm -f /etc/newsyslog.d/org.flynnos.tentacle-oslog.conf /var/db/tentacle-oslog/oslog.pid

if [ "$purge" -eq 1 ]; then
  rm -rf /etc/tentacle /var/db/tentacle /var/db/tentacle-oslog /var/log/tentacle
  rm -f /var/log/org.flynnos.tentacle.err /var/log/org.flynnos.tentacle.err.0 \
    /var/log/org.flynnos.tentacle-oslog.err /var/log/org.flynnos.tentacle-oslog.err.0
  if dscl . -read "/Users/$USER_NAME" > /dev/null 2>&1; then
    dscl . -delete "/Users/$USER_NAME"
  fi
  if dscl . -read "/Groups/$USER_NAME" > /dev/null 2>&1; then
    dscl . -delete "/Groups/$USER_NAME"
  fi
  echo "Purged the config, key, spool, unified-log file, logs and the $USER_NAME user."
else
  echo "Removed the Tentacle; kept /etc/tentacle, /var/db/tentacle (the key), /var/log/tentacle and $USER_NAME."
fi
