# Tiny on purpose: the Home Assistant base image plus the files to install.
# Supervisor 2026.04+ no longer passes BUILD_FROM: this default is what is used.
ARG BUILD_FROM=ghcr.io/home-assistant/base:3.24
FROM ${BUILD_FROM}
COPY run.sh /run.sh
COPY flynnos-cards.js /payload/flynnos-cards.js
COPY fonts /payload/fonts
COPY themes /payload/themes
RUN chmod a+x /run.sh
CMD [ "/run.sh" ]
