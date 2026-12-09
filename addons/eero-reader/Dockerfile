# Build context: the REPOSITORY ROOT, not this folder. The workflow
# .github/workflows/addon-images.yml builds it with
#   docker build -f addons/eero-reader/Dockerfile .
# so the binary is compiled from the checkout of the same commit (nothing is
# fetched at build time) and pushed to ghcr.io/plotnode-field-robotics/<arch>-addon-eero-reader.
# Home Assistant pulls that image (config.yaml sets `image:`); the Supervisor
# does not build this file on the device any more.
#
# Two stages: a Rust Alpine builder makes the static (musl) binary, then the
# Home Assistant base image (has bashio for run.sh) gets the binary and run.sh.
# Both images are pinned by digest (multi-arch indexes: amd64 and arm64).
# No BUILD_FROM argument: the image is built here, not by the Supervisor, and a
# plain FROM line is what Dependabot (docker, /addons/eero-reader) can update.
FROM docker.io/library/rust:1.100-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS build
# build-base: rustls' `ring` provider compiles a little C and assembly.
RUN apk add --no-cache musl-dev build-base
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p eero-reader \
 && strip target/release/eero-reader

FROM ghcr.io/home-assistant/base:3.24-2026.11.1@sha256:5021aac8a4b7f2a1397e23a9749dfe9f736463ffa471df6b200216c68d530fe6
LABEL org.opencontainers.image.source="https://github.com/PlotNode-Field-Robotics/flynnos" \
      org.opencontainers.image.description="FlynnOS Home Assistant app: eero-reader" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
COPY --from=build /src/target/release/eero-reader /usr/local/bin/eero-reader
COPY addons/eero-reader/run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
