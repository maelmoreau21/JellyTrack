# JellyTrack: one Rust binary with the Svelte interface inside.
#   docker build -t jellytrack .                                   Debian, the published image
#   docker build --target distroless -t jellytrack:distroless .    no shell, no package manager

# ── STAGE 1: compile the interface (Node.js is only a build dependency) ──
FROM --platform=$BUILDPLATFORM node:26-alpine@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33 AS frontend-build
WORKDIR /src/frontend
COPY frontend/ ./
RUN npm ci && npm run check && npm run build

# ── STAGE 2: compile the server ──
# Runs on the build machine and cross-compiles for the target: emulating ARM would take hours.
FROM --platform=$BUILDPLATFORM rust:1-slim-trixie@sha256:80ef3a39857119e38e07dec5b547e64e0834a0454a94786fd3b4addf82d18f97 AS builder
ARG TARGETARCH
RUN case "$TARGETARCH" in \
        amd64) rust=x86_64-unknown-linux-gnu; gnu=x86_64-linux-gnu; package=x86-64-linux-gnu ;; \
        arm64) rust=aarch64-unknown-linux-gnu; gnu=aarch64-linux-gnu; package=aarch64-linux-gnu ;; \
        *) echo "Unsupported architecture: $TARGETARCH"; exit 1 ;; \
    esac \
    && apt-get update \
    && apt-get install -y --no-install-recommends cmake make "gcc-$package" "g++-$package" \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add "$rust" \
    && variable="$(echo "$rust" | tr - _)" \
    && { echo "export CARGO_BUILD_TARGET=$rust"; \
         echo "export CARGO_TARGET_$(echo "$variable" | tr a-z A-Z)_LINKER=$gnu-gcc"; \
         echo "export CC_$variable=$gnu-gcc CXX_$variable=$gnu-g++ AR_$variable=$gnu-ar"; } > /target.env

WORKDIR /src
COPY migrations/ ./migrations/
COPY rust/ ./rust/
COPY --from=frontend-build /src/web/svelte ./web/svelte

RUN . /target.env \
    && cargo build --manifest-path rust/Cargo.toml --release --locked -p jellytrack-cli \
    && install -D "rust/target/$CARGO_BUILD_TARGET/release/jellytrack" /out/jellytrack \
    && mkdir -p /data/backups /data/logs

# ── Runtime without shell or package manager ──
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS distroless

WORKDIR /app
COPY --from=builder /out/jellytrack /app/jellytrack
COPY --from=builder --chown=65532:65532 --chmod=770 /data /data

ENV PORT=3000 \
    DATABASE_PATH=/data/jellytrack.db \
    BACKUP_DIR=/data/backups \
    LOG_DIR=/data/logs \
    TZ=UTC

LABEL org.opencontainers.image.source="https://github.com/maelmoreau21/JellyTrack" \
      org.opencontainers.image.description="JellyTrack — Observability & Analytics for Jellyfin" \
      org.opencontainers.image.licenses="MIT"

USER 65532:65532
EXPOSE 3000
VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/jellytrack", "healthcheck"]

ENTRYPOINT ["/app/jellytrack"]

# ── Default runtime: Debian, non-root ──
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runner

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -g 1000 jellytrack \
    && useradd -u 1000 -g jellytrack -s /bin/sh -M jellytrack \
    && mkdir -p /data/backups /data/logs \
    && chown -R jellytrack:jellytrack /data \
    && chmod 770 /data /data/backups /data/logs

WORKDIR /app
COPY --from=builder /out/jellytrack /app/jellytrack

ENV PORT=3000 \
    DATABASE_PATH=/data/jellytrack.db \
    BACKUP_DIR=/data/backups \
    LOG_DIR=/data/logs \
    TZ=UTC

LABEL org.opencontainers.image.source="https://github.com/maelmoreau21/JellyTrack" \
      org.opencontainers.image.description="JellyTrack — Observability & Analytics for Jellyfin" \
      org.opencontainers.image.licenses="MIT"

USER 1000:1000
EXPOSE 3000
VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/jellytrack", "healthcheck"]

ENTRYPOINT ["/app/jellytrack"]
