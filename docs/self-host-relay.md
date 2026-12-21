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

To run the relay and the change queue together, use [`deploy/compose.yaml`](../deploy/compose.yaml), described under [Run the change queue](#run-the-change-queue). The rest of this section runs the relay alone.

This setup is for a host that already has a reverse proxy with TLS, such as Caddy, Traefik, nginx or Coolify. The relay serves plain HTTP on port 3340, and the proxy serves it on `https://relay.example.com`.

[`deploy/relay/Dockerfile`](../deploy/relay/Dockerfile):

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

Changes to different parts of a set are merged: a tab added on each device keeps both tabs. When two devices change the same thing differently, the set has a conflict, and you settle it once in the app or with `quiver conflicts`. Deleted sets stay deleted on every device.

## Run the change queue

Direct sync needs two devices on at the same time. The **change queue** covers the rest: a device that can't reach the others leaves its changes there, and each device collects what it missed when it starts. You can skip the queue, but then a change made on a laptop you then close reaches your other devices only once both are on together.

The queue is `quiver-queue`, a small server you run next to the relay. It never sees your sets:

- Each device seals every change for each other member, with that member's own key. The queue stores only those sealed bytes, plus device ids and times. It can't read names or URLs, and it never merges anything. The devices merge, the same way as in direct sync.
- An entry is deleted once every device it was sealed for has collected it. Entries nobody collects expire after 90 days.
- When you remove a device, the others tell the queue to stop holding entries for it, and they no longer seal new changes for it. It can't read what is sealed for the others.
- The queue uses the relay's token. Anyone with the token can store entries and collect any device's entries, but can't open them, so keep the token secret as you would for the relay.

A new device gets every set from the member it pairs with, so the queue holds only changes, never your whole collection.

Each release publishes the queue as a Docker image, `ghcr.io/piny4man/quiver-queue`, for amd64 and arm64. Its tags are the version (`1.2.0`), the minor (`1.2`), the major (`1`) and `latest`. It keeps its database in the `/data` volume.

### With the relay, in one compose file

[`deploy/compose.yaml`](../deploy/compose.yaml) runs the relay and the queue together with one token. Copy the `deploy` folder to your server, set `RELAY_URL` in `compose.yaml`, then:

```sh
export QUIVER_TOKEN="$(openssl rand -base64 32)"
docker compose up -d --build
```

Point your proxy at `iroh-relay:3340` and at `quiver-queue:3341`, each on its own name, such as `https://relay.example.com` and `https://queue.example.com`. The queue speaks plain HTTP and JSON, so it needs no WebSocket setup.

### Next to a relay you already run

Add the queue service to your compose file, with the relay's token:

```yaml
services:
  quiver-queue:
    image: ghcr.io/piny4man/quiver-queue:1
    environment:
      QUIVER_QUEUE_TOKEN: ${IROH_RELAY_ACCESS_TOKEN}
    expose:
      - "3341"
    volumes:
      - queue-data:/data
    restart: unless-stopped

volumes:
  queue-data:
```

### Coolify

If the relay already runs in Coolify as its own application, built from [`deploy/relay/Dockerfile`](../deploy/relay/Dockerfile), add the queue as a second application next to it. You don't need to touch or redeploy the relay.

1. In the relay's project, add a **Docker Image** application with the image `ghcr.io/piny4man/quiver-queue:1`.
2. Set its port to `3341` and its domain to `https://queue.example.com`, or to `http://queue.example.com` when a Cloudflare Tunnel provides TLS.
3. Add a persistent storage volume mounted at `/data`.
4. Set `QUIVER_QUEUE_TOKEN` to the relay's token. To keep one copy, make the token an environment-level shared variable and reference it as `{{environment.IROH_RELAY_ACCESS_TOKEN}}` in both applications.
5. Turn on the health check with path `/healthz` on port `3341`. It answers `200 ok` without the token.
6. Deploy.

With a Cloudflare Tunnel, route `queue.example.com` to Coolify's proxy too, unless the tunnel already sends a wildcard such as `*.example.com` there.

### Without Docker

Each release also has a `quiver-queue` archive for Linux, `quiver-queue-x86_64-unknown-linux-gnu.tar.xz` or `quiver-queue-aarch64-unknown-linux-gnu.tar.xz`. Unpack it, put `quiver-queue` somewhere such as `/usr/local/bin`, and run it as a systemd service behind a proxy that adds TLS. Set the variables below in the unit's environment file, with `QUIVER_QUEUE_DB` pointing at a file the service can write.

To build it yourself, run `docker build -f deploy/queue/Dockerfile .` from the repository, or `cargo install --git https://github.com/piny4man/quiver quiver-queue`.

### Settings

| Variable | Meaning | Default |
| --- | --- | --- |
| `QUIVER_QUEUE_TOKEN` | The token devices send. Use the relay's. | required |
| `QUIVER_QUEUE_BIND` | The address to listen on. | `0.0.0.0:3341` |
| `QUIVER_QUEUE_DB` | The SQLite database file. | `quiver-queue.db` |
| `QUIVER_QUEUE_MAX_AGE_DAYS` | Days before an uncollected entry expires. | `90` |

To check the queue, `curl https://queue.example.com/healthz` answers `ok` without the token. `/v1/ping` with the header `Authorization: Bearer <token>` answers `204`, and with a wrong token `401`. The image's own health check calls `/healthz`.

### Point Quiver at the queue

On each device, enter the queue URL under **Settings → Sync → Queue** and press **Save**. Under **Devices**, the **Change queue** row shows when this device last synced with the queue, or why it couldn't. `quiver peer sync` syncs with the queue first and prints what it sent and got.

## Do I need iroh-dns-server?

Not for now. Quiver pairs devices with a ticket that already holds the relay URL, so devices don't have to look each other up.

[`iroh-dns-server`](https://crates.io/crates/iroh-dns-server) is worth adding later if devices need to find each other by ID alone. For example, you might change relays and want paired devices to follow without pairing again. It needs a DNS zone you control, and UDP and TCP port 53. That is more to run than the relay, so start with the relay only.
