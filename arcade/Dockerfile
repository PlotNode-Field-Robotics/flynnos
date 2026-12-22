# ARCADE twin image. BASE_IMAGE is a Debian arm64 image pinned by digest (the
# workflow passes trixie-slim and bookworm-slim). Docker is the tool that can
# apply a cgroup memory and CPU cap.
ARG BASE_IMAGE
FROM ${BASE_IMAGE}
# `time` gives GNU /usr/bin/time -v (peak RSS); `git`, `procps` (kill) and `openssh-client` (ssh-keygen) are for tests that build a throwaway repository and signal a daemon; `python3` is for tests that run the Python programs the devices crate sends to a machine (files.py, the PiKVM screen program), which CI's runner has and this image did not.
RUN apt-get update \
 && apt-get install -y --no-install-recommends time git procps openssh-client python3 \
 && rm -rf /var/lib/apt/lists/*
