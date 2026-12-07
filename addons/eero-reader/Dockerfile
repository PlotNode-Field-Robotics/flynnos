# Two stages. The first builds the static (musl) binary from source in the
# Rust Alpine image; the second is the Home Assistant base image, which has
# bashio for the run script. The Supervisor builds this on the device (there is
# no prebuilt image), so the first build takes a few minutes.
#
# The Supervisor's build context is only this folder, so the source is fetched
# from GitHub at EERO_REPO / EERO_REF. Pin EERO_REF to a tag or a commit when you
# release (see README, "Releasing").
# Supervisor 2026.04+ no longer passes BUILD_FROM: this default is what is used.
ARG BUILD_FROM=ghcr.io/home-assistant/base:3.24

FROM docker.io/library/rust:1.97-alpine AS build
ARG EERO_REPO=https://github.com/PlotNode-Field-Robotics/flynnos.git
ARG EERO_REF=main
# build-base: rustls' `ring` provider compiles a little C and assembly.
RUN apk add --no-cache git musl-dev build-base
WORKDIR /src
RUN git clone --depth 1 --branch "${EERO_REF}" "${EERO_REPO}" . \
 && cargo build --release --locked -p eero-reader \
 && strip target/release/eero-reader

FROM ${BUILD_FROM}
COPY --from=build /src/target/release/eero-reader /usr/local/bin/eero-reader
COPY run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
