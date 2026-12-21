# Self-host a relay for Quiver sync

Quiver sync is off by default. With sync off, Quiver makes no network connections.

When you turn sync on, your devices connect to each other directly when they can. When they can't, for example across two home networks or behind a phone hotspot, they pass traffic through a **relay**. Quiver doesn't use a public relay. You run your own with [`iroh-relay`](https://crates.io/crates/iroh-relay), and no traffic goes to n0 or anyone else.

The relay only forwards encrypted packets between your devices. It can't read your tab sets.

## What you need

- A machine that can be reached from the internet: a small VPS, or a home server behind a proxy or tunnel.
- A DNS name for it, such as `relay.example.com`.
- TLS on that name. Your reverse proxy can provide it, or iroh-relay can get a Let's Encrypt certificate itself.
- **TCP 443 only.** Quiver turns off QUIC address discovery, so the relay needs no UDP ports.
- Very little hardware. 1 vCPU and 256 MB of RAM is more than enough for a few devices.

Always protect the relay with a token. Without one, anyone who finds the URL can use your bandwidth.

## Run it with Docker Compose

This setup is for a host that already has a reverse proxy with TLS, such as Caddy, Traefik, nginx or Coolify. The relay serves plain HTTP on port 3340, and the proxy serves it on `https://relay.example.com`.

`Dockerfile`:

```dockerfile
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
```

`compose.yaml`:

```yaml
services:
  iroh-relay:
    build:
      context: .
      args:
        RELAY_URL: https://relay.example.com/
    environment:
      IROH_RELAY_ACCESS_TOKEN: ${IROH_RELAY_ACCESS_TOKEN}
      RUST_LOG: info
    expose:
      - "3340"
    restart: unless-stopped
```

Make a long random token and start the relay:

```sh
export IROH_RELAY_ACCESS_TOKEN="$(openssl rand -base64 32)"
docker compose up -d --build
```

`IROH_RELAY_ACCESS_TOKEN` replaces the placeholder token in the config, so the real token never goes into the image. Store it in your platform's secrets, not in the compose file.

Point your proxy at `iroh-relay:3340`. The proxy must pass WebSocket upgrades through. Caddy, Traefik and Coolify do this by default. For nginx, set `proxy_http_version 1.1` and forward the `Upgrade` and `Connection` headers.

### Coolify

1. Create a **Docker Compose** resource from the two files above.
2. Set the domain of the `iroh-relay` service to `https://relay.example.com:3340`. Coolify gets the certificate and proxies 443 to port 3340.
3. Add `IROH_RELAY_ACCESS_TOKEN` as a secret environment variable, then deploy.

### Cloudflare Tunnel

If your server has no public IP, `cloudflared` can expose it. Add an ingress rule from `relay.example.com` to `http://iroh-relay:3340`. Tunnels carry WebSockets, and the relay needs nothing else.

### A VPS without a proxy

iroh-relay can serve TLS itself and get a certificate from Let's Encrypt. This needs ports 80 and 443 open. Drop the proxy and use this config instead:

```toml
enable_relay = true
http_bind_addr = "[::]:80"
enable_quic_addr_discovery = false
enable_metrics = false

[tls]
cert_mode = "LetsEncrypt"
hostname = ["relay.example.com"]
contact = "you@example.com"
https_bind_addr = "[::]:443"
cert_dir = "/var/lib/iroh-relay"

[access]
shared_token = ["placeholder"]
```

Run it as a systemd service with `IROH_RELAY_ACCESS_TOKEN` set in the unit's environment file.

## Point Quiver at your relay

On each device:

1. Open **Settings** at the bottom of the sidebar. It opens on the **Sync** section.
2. Turn on **Sync with my other devices**.
3. Enter the relay URL, for example `relay.example.com`. A bare host means `https://`.
4. Enter the token. Quiver asks for it once and saves it in the system keyring (Secret Service on Linux), never in its database. After that you can **Change token** or **Remove token** at any time.
5. Press **Test connection**. You should see "Connected to relay.example.com in … ms". If the token is wrong, you see "the relay rejected the token".
6. Press **Save**.

Sync needs a system keyring, such as GNOME Keyring or KWallet. Without one, there is nowhere safe to keep the token, so Quiver shows a warning and you can't turn sync on.

These settings belong to each device and are never synced.

## Pair your devices

You pair each device once, with a ticket. A ticket holds this device's id, its relay and a secret. It works once and expires after 10 minutes.

Paired devices form a sync group, and every member syncs with every other member. To add a third device, pair it with any one member: it gets the member list and the group key from that member, and the others learn of it on their next sync. Only the new device and the member you pair it with need to be on.

1. Turn sync on in each device's **Settings → Sync** section, as above, and press **Save**. The **Devices** section appears below.
2. On the first device, press **Add a device**, then **Copy**. Keep Quiver open on this device until pairing is done.
3. Send the ticket to the other device, for example in a message to yourself. Anyone who has the ticket can pair with this device in the next 10 minutes, so don't post it in public.
4. On the second device, paste the ticket into **Paste a ticket from the other device** and press **Pair**. You see "Paired with …". The new device lists every member, and the member lists the new device.

While the app runs, it syncs every 30 seconds and right after each change you make. Sets from the other device show up in the sidebar. Under **Devices**, each device shows when it last synced, or why the last sync failed. Use **Rename** to name a device on this device only. **Remove** removes a device from the group on every member, and changes the group key so the removed device can't sync or get new changes. To bring it back, pair it again.

You can also pair from the command line, with the app closed. `quiver pair` prints a ticket and waits for the other device. `quiver pair <ticket>` joins the device that printed it. The app and the CLI use the same device id, so don't run both at once.

The older `peer` commands are hidden from `quiver --help` but still work. `quiver peer list` shows the paired devices, `quiver peer remove <id>` removes one from the group, and `quiver peer sync` syncs once without the app and prints what it sent to and got from each device.

Each set syncs as a whole. When two devices change the same set, the newer change wins, and the older one is lost. Deleted sets stay deleted on every device.

## Do I need iroh-dns-server?

Not for now. Quiver pairs devices with a ticket that already holds the relay URL, so devices don't have to look each other up.

[`iroh-dns-server`](https://crates.io/crates/iroh-dns-server) is worth adding later if devices need to find each other by ID alone. For example, you might change relays and want paired devices to follow without pairing again. It needs a DNS zone you control, and UDP and TCP port 53. That is more to run than the relay, so start with the relay only.
