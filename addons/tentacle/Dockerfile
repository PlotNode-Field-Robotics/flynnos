# Build context: the REPOSITORY ROOT, not this folder. The workflow
# .github/workflows/addon-images.yml builds it with
#   docker build -f addons/tentacle/Dockerfile .
# so the binary is compiled from the checkout of the same commit (nothing is
# fetched at build time) and pushed to ghcr.io/plotnode-field-robotics/<arch>-addon-tentacle.
# Home Assistant pulls that image (config.yaml sets `image:`); the Supervisor
# does not build this file on the device.
#
# Two stages: a Rust Alpine builder makes the static (musl) Tentacle, the same
# recipe as the other apps and tentacle-release.yml. The runtime is the Debian
# Home Assistant base (bashio for run.sh) because the journal collector needs
# `journalctl`: Alpine has none, and HA OS writes zstd-compressed journals that
# Debian 13's systemd 257 reads (FT-821 H3). Both images are pinned by digest
# (multi-arch indexes: amd64 and arm64). No BUILD_FROM argument: a plain FROM
# line is what Dependabot (docker, /addons/tentacle) can update.
# The tag is the workspace's Rust (rust-toolchain.toml); a test keeps it so.
FROM docker.io/library/rust:1.97-alpine@sha256:3c38f3f82c2f3d73da3b38e18d279393a04cb43ddded0e35088a8c3324d40900 AS build
# build-base: `ring` (the device key and rustls) compiles a little C and assembly.
RUN apk add --no-cache musl-dev build-base
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p tentacle --bin tentacle \
 && strip target/release/tentacle \
 && if readelf -l target/release/tentacle | grep -q 'program interpreter'; then \
      echo "tentacle is not static" >&2; exit 1; \
    fi

FROM ghcr.io/home-assistant/base-debian:trixie-2026.11.1@sha256:a7e1db1748f4b3c2d5c01d680f5f85ab32bfd3a0d320d1a9647e6a74e049ed9e
LABEL org.opencontainers.image.source="https://github.com/PlotNode-Field-Robotics/flynnos" \
      org.opencontainers.image.description="FlynnOS Home Assistant app: tentacle" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
# journalctl only (Debian ships it in the systemd package). Nothing here runs
# systemd; the container's init is the base image's s6.
#
# Not pinned to an exact version on purpose: Debian's archive keeps only the
# newest point release of a stable suite, so `systemd=257.x-y` would break
# every rebuild after the next stable or security update. What bounds it: the
# base digest fixes the suite (trixie), trixie's systemd stays 257 for the
# release's life (stable updates are fixes only), and the smoke check below
# fails the build on any other major version, because 257 is the reader we
# know handles HA OS 18's journal.
RUN apt-get update \
 && apt-get install -y --no-install-recommends systemd \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/tentacle /usr/local/bin/tentacle
COPY crates/tentacle/dist/ha-app/tentacle.ha-app.toml /etc/tentacle/tentacle.ha-app.toml
COPY addons/tentacle/tentacle-config.sh /usr/local/bin/tentacle-config
COPY addons/tentacle/options.sh /usr/local/lib/tentacle-options.sh
COPY addons/tentacle/run.sh /run.sh
RUN chmod a+x /run.sh /usr/local/bin/tentacle-config
# Smoke check at build time, on synthetic values: the binary runs, journalctl
# is there and is systemd 257, and the config run.sh writes passes the Tentacle's own check.
RUN tentacle --version \
 && jq --version \
 && v="$(journalctl --version | head -n 1)" && echo "$v" \
 && case "$v" in "systemd 257 "*) ;; *) echo "expected systemd 257, got: $v" >&2; exit 1 ;; esac \
 && d="$(mktemp -d)" \
 && tentacle-config /etc/tentacle/tentacle.ha-app.toml "$d" DV-0 https://kora.example.test:8443 \
      0000000000000000000000000000000000000000000000000000000000000000 \
 && tentacle check-config --config "$d/tentacle.toml" \
 && rm -rf "$d"
CMD [ "/run.sh" ]
