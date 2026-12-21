# iroh-relay for Quiver sync. See docs/self-host-relay.md.

FROM rust:1-bookworm AS build
RUN cargo install iroh-relay@1.7.0 --features server --locked

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/cargo/bin/iroh-relay /usr/local/bin/iroh-relay

# The public URL clients dial, with a trailing slash, e.g. https://relay.example.com/
ARG RELAY_URL
RUN test -n "$RELAY_URL" && printf '%s\n' \
  'enable_relay = true' \
  'http_bind_addr = "0.0.0.0:3340"' \
  'enable_quic_addr_discovery = false' \
  'enable_metrics = false' \
  "relay_urls = [\"$RELAY_URL\"]" \
  '' \
  '[access]' \
  '# Replaced at runtime by IROH_RELAY_ACCESS_TOKEN.' \
  'shared_token = ["placeholder"]' \
  > /etc/iroh-relay.toml

RUN useradd --system relay
USER relay
EXPOSE 3340
HEALTHCHECK CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/3340"]
CMD ["iroh-relay", "--config-path", "/etc/iroh-relay.toml"]
