# syntax=docker/dockerfile:1

# --- Frontend ---------------------------------------------------------
FROM node:24-bookworm-slim AS frontend

WORKDIR /src/web

RUN corepack enable

COPY web/package.json web/pnpm-lock.yaml ./
RUN --mount=type=cache,target=/root/.local/share/pnpm/store \
    pnpm install --frozen-lockfile

COPY web/ ./
RUN --mount=type=cache,target=/root/.local/share/pnpm/store \
    pnpm build

# --- External tools (Tectonic, OfficeCLI) --------------------------------
FROM debian:trixie-slim AS tools

ARG TARGETARCH

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /tools

# Pinned releases, each verified against its published SHA-256 before use.
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) \
            tectonic_triple=x86_64-unknown-linux-musl; \
            tectonic_sha=8533d07f9ccbd7a65824b9e0459041bca34af1eb33daba48f59215593753a3b7; \
            officecli_asset=officecli-linux-x64; \
            officecli_sha=cd86f8811322388cbc3790f720aa712271182b467b94b21cc4e32b7d124e9396 \
            ;; \
        arm64) \
            tectonic_triple=aarch64-unknown-linux-musl; \
            tectonic_sha=b10954a95404f3ab2328d2fa59a5ebab8e657f893fab096f98be8db7c0c979b8; \
            officecli_asset=officecli-linux-arm64; \
            officecli_sha=c70f153ade9e0a141b5054f6aa9b98b26d2066de121c35da9541cf25f5d30c48 \
            ;; \
        *) echo "unsupported TARGETARCH: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o tectonic.tar.gz "https://github.com/tectonic-typesetting/tectonic/releases/download/tectonic%400.17.0/tectonic-0.17.0-${tectonic_triple}.tar.gz"; \
    echo "${tectonic_sha}  tectonic.tar.gz" | sha256sum -c -; \
    tar -xzf tectonic.tar.gz; \
    chmod +x tectonic; \
    rm tectonic.tar.gz; \
    curl -fsSL -o officecli "https://github.com/iOfficeAI/OfficeCLI/releases/download/v1.0.165/${officecli_asset}"; \
    echo "${officecli_sha}  officecli" | sha256sum -c -; \
    chmod +x officecli

# --- Server build -------------------------------------------------------
FROM rust:1-trixie AS builder

WORKDIR /src

# Workspace manifests first so dependency compilation is cached
# independently of the actual source changes.
COPY Cargo.toml Cargo.lock ./
COPY crates/core/Cargo.toml crates/core/Cargo.toml
COPY crates/server/Cargo.toml crates/server/Cargo.toml
COPY crates/eval/Cargo.toml crates/eval/Cargo.toml
COPY app/src-tauri/Cargo.toml app/src-tauri/Cargo.toml

COPY crates/core/src crates/core/src
COPY crates/core/build.rs crates/core/build.rs
COPY crates/core/migrations crates/core/migrations
COPY crates/server/src crates/server/src
COPY crates/eval/src crates/eval/src
COPY app/src-tauri/build.rs app/src-tauri/build.rs
COPY app/src-tauri/src app/src-tauri/src

COPY --from=frontend /src/web/build web/build

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release -p tekmeris-server --features embedded-frontend \
    && cp target/release/tekmeris /src/tekmeris

# --- Runtime --------------------------------------------------------------
FROM debian:trixie-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin tekmeris

COPY --from=builder /src/tekmeris /usr/local/bin/tekmeris
COPY --from=tools /tools/tectonic /usr/local/bin/tectonic
COPY --from=tools /tools/officecli /usr/local/bin/officecli
COPY docker/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod +x /usr/local/bin/entrypoint.sh

ENV TEKMERIS_DATA_DIR=/data \
    TEKMERIS_BIND=0.0.0.0:8080 \
    TEKMERIS_TECTONIC=/usr/local/bin/tectonic \
    TEKMERIS_OFFICECLI=/usr/local/bin/officecli

VOLUME ["/data"]
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/api/health || exit 1

STOPSIGNAL SIGTERM

# Starts as root so the entrypoint can fix up ownership of the (possibly
# host-created) /data bind mount, then drops to the unprivileged user
# before exec'ing the server.
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
CMD ["/usr/local/bin/tekmeris"]
