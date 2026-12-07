# Built from a checkout of this repository (F-053: images are built on GitHub
# runners and published to GHCR), with the repository root as the build context:
#
#   docker build -f addons/ecoflow-reader/Dockerfile .
#
# Stage one builds the static (musl) binary from the checked-out source in the
# Rust Alpine image; stage two is the Home Assistant base image, which has
# bashio for the run script. Nothing is fetched from GitHub at build time.
ARG BUILD_FROM=ghcr.io/home-assistant/base:3.24

FROM docker.io/library/rust:1.97-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p ecoflow-reader --bin ecoflow-reader \
 && strip target/release/ecoflow-reader

FROM ${BUILD_FROM}
COPY --from=build /src/target/release/ecoflow-reader /usr/local/bin/ecoflow-reader
COPY addons/ecoflow-reader/run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
