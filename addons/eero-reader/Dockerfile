# Two stages. The first builds the static (musl) binary from source in the
# Rust Alpine image; the second is the Home Assistant base image, which has
# bashio for the run script. The Supervisor builds this on the device (there is
# no prebuilt image), so the first build takes a few minutes.
#
# The Supervisor's build context is only this folder, so the source is fetched
# from GitHub at EERO_REPO / EERO_REF. Pin EERO_REF to a tag or a commit when you
# release (see README, "Releasing").
# Supervisor 2026.04+ no longer passes BUILD_FROM: this default is what is used.
# Both images are pinned by digest (multi-arch indexes: amd64 and arm64, so the
# Yellow's CM4/CM5 gets its aarch64 image). Move them by hand: Dependabot has
# no docker entry for addons/ yet.
ARG BUILD_FROM=ghcr.io/home-assistant/base:3.24-2026.11.1@sha256:5021aac8a4b7f2a1397e23a9749dfe9f736463ffa471df6b200216c68d530fe6

FROM docker.io/library/rust:1.97-alpine@sha256:3c38f3f82c2f3d73da3b38e18d279393a04cb43ddded0e35088a8c3324d40900 AS build
ARG EERO_REPO=https://github.com/PlotNode-Field-Robotics/flynnos.git
# A branch, a tag or a full commit sha (fetched directly, so a sha works too).
ARG EERO_REF=main
# build-base: rustls' `ring` provider compiles a little C and assembly.
RUN apk add --no-cache git musl-dev build-base
WORKDIR /src
RUN git init -q . \
 && git fetch -q --depth 1 "${EERO_REPO}" "${EERO_REF}" \
 && git checkout -q FETCH_HEAD \
 && cargo build --release --locked -p eero-reader \
 && strip target/release/eero-reader

FROM ${BUILD_FROM}
COPY --from=build /src/target/release/eero-reader /usr/local/bin/eero-reader
COPY run.sh /run.sh
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
