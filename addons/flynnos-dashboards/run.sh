#!/usr/bin/with-contenv bashio
# Copies the card bundle, fonts and theme into the Home Assistant config
# folder, only touching a file when its content changed, then exits. Shell is
# fine here: it only drives `cp` (CLAUDE.md, "Shell is fine only where it just
# drives other tools"). It never reads or writes anything else in /homeassistant.
set -e
CFG=/homeassistant
VER="$(bashio::addon.version)"

install_file() { # src dest
    if [ -f "$2" ] && cmp -s "$1" "$2"; then return 0; fi
    mkdir -p "$(dirname "$2")"
    cp "$1" "$2.tmp" && mv "$2.tmp" "$2"
    bashio::log.info "installed $2"
}

NEW_WWW=0; [ -d "$CFG/www" ] || NEW_WWW=1
for f in /payload/flynnos-cards.js; do install_file "$f" "$CFG/www/flynnos/$(basename "$f")"; done
for f in /payload/fonts/*.woff2; do install_file "$f" "$CFG/www/flynnos/fonts/$(basename "$f")"; done
install_file /payload/fonts/OFL.txt "$CFG/www/flynnos/fonts/OFL.txt"
install_file /payload/themes/flynnos-plotnode.yaml "$CFG/themes/flynnos-plotnode.yaml"
printf '%s\n' "$VER" > /tmp/VERSION
install_file /tmp/VERSION "$CFG/www/flynnos/VERSION"

bashio::log.info "FlynnOS Dashboards ${VER} installed."
bashio::log.info "Reload themes (Developer tools, YAML) or restart; the resource URL is /local/flynnos/flynnos-cards.js?v=${VER}"
if [ "$NEW_WWW" = 1 ]; then
    bashio::log.warning "Created /config/www for the first time: restart Home Assistant Core so it serves /local/."
fi
