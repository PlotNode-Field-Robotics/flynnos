#!/bin/bash
# FT-1391: docker-events-proxy.socket and .service are ordered after
# docker.service. systemd loads them beside a stand-in Docker and must find no
# ordering cycle and nothing wrong with them; the socket without
# DefaultDependencies=no must give a cycle, which shows that it looks.
# Usage: check-docker-proxy-units.sh [REPO_DIR]
set -euo pipefail
dist=$(cd "${1:-$(dirname "$0")/..}/crates/tentacle/dist" && pwd)
command -v systemd-analyze > /dev/null || {
  echo "check-docker-proxy-units: systemd-analyze is missing" >&2
  exit 1
}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# verify DIR SOCKET_FILE: what systemd-analyze says about the three units.
verify() {
  mkdir -p "$1/docker.service.wants"
  # as docker-ce's: an ordinary service, so after basic.target
  printf '[Unit]\nRequires=basic.target\nAfter=basic.target\n[Service]\nExecStart=/bin/true\n' \
    > "$1/docker.service"
  cp "$2" "$1/docker-events-proxy.socket"
  # the program is not installed here
  sed 's|^ExecStart=.*|ExecStart=/bin/true|' "$dist/docker-events-proxy.service" \
    > "$1/docker-events-proxy.service"
  # what `systemctl enable` makes from WantedBy=docker.service
  ln -s "$1/docker-events-proxy.socket" "$1/docker.service.wants/docker-events-proxy.socket"
  systemd-analyze verify --man=no "$1/docker.service" "$1/docker-events-proxy.socket" \
    "$1/docker-events-proxy.service" 2>&1 || true
}

said=$(verify "$work/units" "$dist/docker-events-proxy.socket")
if grep -E 'ordering cycle|docker-events-proxy\.(socket|service):' <<< "$said"; then
  echo "check-docker-proxy-units: systemd does not take the units as they are" >&2
  exit 1
fi
sed '/^DefaultDependencies=no$/d' "$dist/docker-events-proxy.socket" > "$work/cyclic.socket"
said=$(verify "$work/cycle" "$work/cyclic.socket")
if ! grep -m 1 'ordering cycle' <<< "$said"; then
  echo "$said" >&2
  echo "check-docker-proxy-units: no cycle found without DefaultDependencies=no: the check is blind" >&2
  exit 1
fi
echo "check-docker-proxy-units: $(systemd-analyze --version | head -n 1): no ordering cycle, and one without DefaultDependencies=no (above): ok"
