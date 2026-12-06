# ARCADE twin image. BASE_IMAGE is a Debian arm64 image pinned by digest (the
# workflow passes trixie-slim and bookworm-slim). Docker is the tool that can
# apply a cgroup memory and CPU cap.
ARG BASE_IMAGE
FROM ${BASE_IMAGE}
# `time` gives GNU /usr/bin/time -v (peak RSS); `git` and `procps` (kill) are for tests that build a throwaway repository and signal a daemon.
RUN apt-get update \
 && apt-get install -y --no-install-recommends time git procps \
 && rm -rf /var/lib/apt/lists/*
