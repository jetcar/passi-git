FROM node:24-alpine AS frontend-builder

WORKDIR /web
COPY web/package*.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

FROM rust:1.98.1-alpine AS rust-builder

RUN apk add --no-cache musl-dev cargo-auditable

WORKDIR /src/backend
COPY backend/Cargo.toml backend/Cargo.lock ./
COPY backend/migrations ./migrations
COPY backend/src ./src
RUN cargo auditable build --release --locked --bin passi-git

FROM alpine:3.25 AS runtime

ARG OS_PATCH_RUN_ID=local
RUN echo "os-patch-run=${OS_PATCH_RUN_ID}" >/dev/null \
    && apk upgrade --no-cache \
    && apk add --no-cache git ca-certificates curl mimalloc2 \
    && adduser -D -u 1001 appuser \
    && mkdir -p /data/repos /data/tmp \
    && chown -R appuser:appuser /data

WORKDIR /app
COPY --from=rust-builder /src/backend/target/release/passi-git /usr/local/bin/passi-git
COPY --from=frontend-builder /web/dist /app/public

ENV LD_PRELOAD=/usr/lib/libmimalloc.so.2 \
    PASSI_GIT_LISTEN=0.0.0.0:5094 \
    PASSI_GIT_DATA_DIR=/data \
    PASSI_GIT_WWWROOT=/app/public \
    TMPDIR=/data/tmp

USER appuser
EXPOSE 5094

HEALTHCHECK --interval=10s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:5094/health || exit 1

ENTRYPOINT ["/usr/local/bin/passi-git"]
