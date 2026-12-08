# Build context: the REPOSITORY ROOT, not this folder. The workflow
# .github/workflows/addon-images.yml builds it with
#   docker build -f addons/flynnos-dashboards/Dockerfile .
# and pushes ghcr.io/plotnode-field-robotics/<arch>-addon-flynnos-dashboards.
# Home Assistant pulls that image (config.yaml sets `image:`); the Supervisor
# does not build this file on the device any more.
#
# Tiny on purpose: the Home Assistant base image (has bashio for run.sh) plus
# the files to install. No compile step. The base image is pinned by tag and
# digest (multi-arch index: amd64 and arm64) in a plain FROM line, which
# Dependabot (docker, /addons/*) keeps current.
FROM ghcr.io/home-assistant/base:3.24-2026.11.1@sha256:5021aac8a4b7f2a1397e23a9749dfe9f736463ffa471df6b200216c68d530fe6
LABEL org.opencontainers.image.source="https://github.com/PlotNode-Field-Robotics/flynnos" \
      org.opencontainers.image.description="FlynnOS Home Assistant app: flynnos-dashboards" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
COPY addons/flynnos-dashboards/run.sh /run.sh
COPY addons/flynnos-dashboards/flynnos-cards.js /payload/flynnos-cards.js
COPY addons/flynnos-dashboards/fonts /payload/fonts
COPY addons/flynnos-dashboards/themes /payload/themes
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
