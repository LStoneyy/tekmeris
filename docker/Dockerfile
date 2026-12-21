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
COPY docker/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod +x /usr/local/bin/entrypoint.sh

ENV TEKMERIS_DATA_DIR=/data \
    TEKMERIS_BIND=0.0.0.0:8080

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
