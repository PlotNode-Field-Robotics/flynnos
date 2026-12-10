# Build context: the REPOSITORY ROOT, not this folder. The workflow
# .github/workflows/addon-images.yml builds it with
#   docker build -f addons/ecoflow-reader/Dockerfile .
# so the binary is compiled from the checkout of the same commit (nothing is
# fetched at build time) and pushed to ghcr.io/plotnode-field-robotics/<arch>-addon-ecoflow-reader.
# Home Assistant pulls that image (config.yaml sets `image:`); the Supervisor
# does not build this file on the device.
#
# Two stages: a Rust Alpine builder makes the static (musl) binary, then the
# Home Assistant base image (has bashio for run.sh) gets the binary and run.sh.
# Both images are pinned by digest (multi-arch indexes: amd64 and arm64).
# No BUILD_FROM argument: the image is built here, not by the Supervisor, and a
# plain FROM line is what Dependabot (docker, /addons/ecoflow-reader) can update.
FROM docker.io/library/rust:1.100-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS build
# No TLS stack (plain-TCP MQTT to the local broker), so musl-dev is enough.
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p ecoflow-reader --bin ecoflow-reader \
 && strip target/release/ecoflow-reader

FROM ghcr.io/home-assistant/base:3.24-2026.11.1@sha256:5021aac8a4b7f2a1397e23a9749dfe9f736463ffa471df6b200216c68d530fe6
LABEL org.opencontainers.image.source="https://github.com/PlotNode-Field-Robotics/flynnos" \
      org.opencontainers.image.description="FlynnOS Home Assistant app: ecoflow-reader" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
COPY --from=build /src/target/release/ecoflow-reader /usr/local/bin/ecoflow-reader
COPY addons/ecoflow-reader/run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
