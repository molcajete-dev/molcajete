# syntax=docker/dockerfile:1.7
#
# molcajete images: the web gateway (with embedded wasm client) and molcajeted.
#
#   docker build --target gateway -t molcajete-gateway .
#   docker build --target daemon  -t molcajeted .
#
# CARGO_PROFILE=release (default) produces smaller release binaries.
# Use `--build-arg CARGO_PROFILE=profiling` to keep line tables for CPU
# flamegraph symbolization.

ARG RUST_VERSION=1.94
ARG DEBIAN_SUITE=trixie
ARG BUN_VERSION=1.4.0

# ---------------------------------------------------------------------------
FROM oven/bun:${BUN_VERSION} AS bun

FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS web-toolchain
ARG WASM_BINDGEN_VERSION=0.2.130
RUN apt-get update \
 && apt-get install -y --no-install-recommends binaryen \
 && rm -rf /var/lib/apt/lists/*
RUN rustup target add wasm32-unknown-unknown
COPY --from=bun /usr/local/bin/bun /usr/local/bin/bun
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install wasm-bindgen-cli --version "${WASM_BINDGEN_VERSION}" --locked

FROM web-toolchain AS web-build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    scripts/build-web.sh; \
    mkdir -p /out; \
    cp -r web/dist /out/web; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS licenses
ARG CARGO_ABOUT_VERSION=0.9.3
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    cargo install cargo-about --version "${CARGO_ABOUT_VERSION}" --locked --features cli
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    set -eux; \
    scripts/licenses.sh /out/licenses; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS daemon-build
ARG CARGO_PROFILE=release
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    cargo build --locked --profile "${CARGO_PROFILE}" -p molcajete-daemon; \
    mkdir -p /out/bin; \
    cp "target/${CARGO_PROFILE}/molcajeted" /out/bin/; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM rust:${RUST_VERSION}-${DEBIAN_SUITE} AS gateway-build
ARG CARGO_PROFILE=release
WORKDIR /src
COPY . .
COPY --from=web-build /out/web /src/web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eux; \
    cargo build --locked --profile "${CARGO_PROFILE}" --features embed-web -p molcajete-gateway; \
    mkdir -p /out/bin; \
    cp "target/${CARGO_PROFILE}/molcajete-gateway" /out/bin/; \
    chmod -R a+rX /out

# ---------------------------------------------------------------------------
FROM debian:${DEBIAN_SUITE}-slim AS runtime-base
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin molcajete
LABEL org.opencontainers.image.source="https://github.com/molcajete-dev/molcajete" \
      org.opencontainers.image.url="https://github.com/molcajete-dev/molcajete" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.vendor="molcajete-dev"
COPY --from=licenses /out/licenses /usr/share/doc/molcajete
ENV MOLCAJETE_LOG_FORMAT=json
ENTRYPOINT ["/usr/bin/tini", "--"]

# ---------------------------------------------------------------------------
FROM runtime-base AS daemon
LABEL org.opencontainers.image.title="molcajeted" \
      org.opencontainers.image.description="Guacamole-compatible remote desktop proxy daemon (RDP, VNC, SSH)" \
      org.opencontainers.image.licenses="Apache-2.0 AND GPL-2.0-or-later"
# ffmpeg provides the video encoders (libsvtav1, libx265, libx264); it runs as
# a child process and is not linked. Debian builds it under the GPL, so a
# published image needs its source packages: .github/workflows/image-sources.yml.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg \
 && rm -rf /var/lib/apt/lists/*
COPY --from=daemon-build /out/bin/molcajeted /usr/local/bin/molcajeted
ENV MOLCAJETED_BIND_HOST=0.0.0.0 \
    MOLCAJETED_BIND_PORT=4822
USER molcajete
EXPOSE 4822 9100
CMD ["molcajeted"]

# ---------------------------------------------------------------------------
FROM runtime-base AS gateway
LABEL org.opencontainers.image.title="molcajete-gateway" \
      org.opencontainers.image.description="Clientless remote desktop web gateway and WebAssembly client"
COPY --from=gateway-build /out/bin/molcajete-gateway /usr/local/bin/molcajete-gateway
COPY --from=web-build /out/web/licenses.md /usr/share/doc/molcajete/THIRD_PARTY_LICENSES-web.md
# Without MOLCAJETE_DATABASE_URL, users and connections are kept in SQLite
# under MOLCAJETE_DATA_DIR: mount a volume there to keep them.
# Mounting /etc/molcajete/gateway.toml is optional: when absent, the gateway
# starts with built-in defaults and logs the generated initial admin password.
RUN install -d -o molcajete -g molcajete /var/lib/molcajete \
 && mkdir -p /etc/molcajete
WORKDIR /etc/molcajete
ENV MOLCAJETE_LISTEN=0.0.0.0:8080 \
    MOLCAJETE_DATA_DIR=/var/lib/molcajete
VOLUME /var/lib/molcajete
USER molcajete
EXPOSE 8080 9100
CMD ["molcajete-gateway"]
