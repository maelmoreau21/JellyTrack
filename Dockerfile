# Compile the complete frontend; Node is only a build dependency.
FROM --platform=$BUILDPLATFORM node:26-alpine@sha256:454d0b047f8c94058fee4e5c4c05c6ff84eb61989321c334cbb6f343f295a9eb AS frontend-build
WORKDIR /src/frontend
COPY frontend/ ./
RUN npm ci && npm run check && npm run build

# ── STAGE 1: Build static Go executable ──
FROM --platform=$BUILDPLATFORM golang:1.27-alpine@sha256:70bd7ddea8b6cbe5d6943cde279d6b67feb10cc924fb9100d1d8757c1575b280 AS builder

RUN apk add --no-cache ca-certificates tzdata

WORKDIR /src

# Download Go modules
COPY go.mod go.sum ./
# Avoid proxy HTTP/2 stream failures; retry transient download errors.
# Keep this setting scoped to module downloads, not the application runtime.
RUN attempt=1; \
    until GODEBUG=http2client=0 go mod download; do \
        if [ "$attempt" -ge 3 ]; then exit 1; fi; \
        echo "Module download failed; retrying ($attempt/3)..."; \
        sleep "$((attempt * 5))"; \
        attempt="$((attempt + 1))"; \
    done

# Copy the entire Go source tree (including web/dist and migrations)
COPY . .
RUN rm -rf /src/web/svelte
COPY --from=frontend-build /src/web/svelte ./web/svelte

# Target architecture provided by Docker Buildx
ARG TARGETOS
ARG TARGETARCH

# Build static binary with optimizations
RUN CGO_ENABLED=0 GOOS=${TARGETOS:-linux} GOARCH=${TARGETARCH:-amd64} \
    go build -trimpath -ldflags="-s -w -buildid=" -o /out/jellytrack ./cmd/jellytrack


# Optional isolated CI/QA target. It shares the builder's downloaded modules,
# excludes local scratch fixtures through .dockerignore, and never runs in the
# production runner image.
FROM builder AS security-tests
RUN apk add --no-cache gcc musl-dev
RUN CGO_ENABLED=1 go test -race ./...
RUN go vet ./...

# ── STAGE 2: Minimal non-root runner image ──
FROM alpine:3.25@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc AS runner

RUN apk add --no-cache ca-certificates tzdata \
    && addgroup -g 1000 jellytrack \
    && adduser -u 1000 -G jellytrack -s /bin/sh -D jellytrack \
    && mkdir -p /data/backups /data/logs /tmp \
    && chown -R jellytrack:jellytrack /data \
    && chmod 770 /data /data/backups /data/logs \
    && chmod 1777 /tmp

WORKDIR /app

# Copy executable
COPY --from=builder /out/jellytrack /app/jellytrack

ENV PORT=3000 \
    DATABASE_PATH=/data/jellytrack.db \
    BACKUP_DIR=/data/backups \
    LOG_DIR=/data/logs \
    TZ=UTC

# OCI labels
LABEL org.opencontainers.image.source="https://github.com/maelmoreau21/JellyTrack" \
      org.opencontainers.image.description="JellyTrack — Observability & Analytics for Jellyfin (100% Go)" \
      org.opencontainers.image.licenses="MIT"

USER 1000:1000

EXPOSE 3000

VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/jellytrack", "healthcheck"]

ENTRYPOINT ["/app/jellytrack"]
