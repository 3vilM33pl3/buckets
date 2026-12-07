# Build environment for the Debian packages: Debian 12, so the binaries run on
# Debian 12+ and Ubuntu 22.04+.
FROM rust:1-bookworm
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev \
      binutils xz-utils \
 && rm -rf /var/lib/apt/lists/*
