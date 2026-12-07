# Two stages. The first builds the static (musl) binary from source in the
# Rust Alpine image; the second is the Home Assistant base image, which has
# bashio for the run script. The Supervisor builds this on the device (there is
# no prebuilt image), so the first build takes a few minutes.
#
# The Supervisor's build context is only this folder, so the source is fetched
# from GitHub at EG4_REPO / EG4_REF. Pin EG4_REF to a tag or a commit when you
# release (see README, "Releasing").
# Supervisor 2026.04+ no longer passes BUILD_FROM: this default is what is used.
ARG BUILD_FROM=ghcr.io/home-assistant/base:3.24

FROM docker.io/library/rust:1.97-alpine AS build
ARG EG4_REPO=https://github.com/PlotNode-Field-Robotics/flynnos.git
ARG EG4_REF=main
RUN apk add --no-cache git musl-dev
WORKDIR /src
RUN git clone --depth 1 --branch "${EG4_REF}" "${EG4_REPO}" . \
 && cargo build --release --locked -p eg4-reader \
 && strip target/release/eg4-reader

FROM ${BUILD_FROM}
COPY --from=build /src/target/release/eg4-reader /usr/local/bin/eg4-reader
COPY run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
