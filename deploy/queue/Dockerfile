# The Quiver change queue. Build from the repository root:
#
#   docker build -f deploy/queue/Dockerfile -t quiver-queue .
#
# Releases publish this image as ghcr.io/piny4man/quiver-queue.

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p quiver-queue \
 && cp target/release/quiver-queue /usr/local/bin/quiver-queue

FROM debian:bookworm-slim
LABEL org.opencontainers.image.source="https://github.com/piny4man/quiver" \
      org.opencontainers.image.description="Quiver change queue: holds encrypted changes for devices that are off" \
      org.opencontainers.image.licenses="GPL-3.0-or-later"
# curl is for health checks: platforms such as Coolify run them inside the
# container.
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/quiver-queue /usr/local/bin/quiver-queue
RUN useradd --system queue \
 && mkdir /data \
 && chown queue /data
USER queue
ENV QUIVER_QUEUE_DB=/data/quiver-queue.db
VOLUME /data
EXPOSE 3341
HEALTHCHECK CMD ["curl", "-fsS", "http://127.0.0.1:3341/healthz"]
CMD ["quiver-queue"]
