<p align="center"><img src="crates/quiver-app/assets/icons/256.png" width="128" height="128" alt="Quiver logo"></p>

# Quiver

Quiver saves sets of browser tabs and opens each set in one new window of your default browser. It uses the browser's normal command line, with no extension.

It supports Brave, Zen and Firefox on Linux, either installed normally or as a Flatpak. Other browsers fall back to `xdg-open`, which opens each URL on its own.

## Install

On Linux (x86_64 or aarch64), run:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/piny4man/quiver/releases/latest/download/quiver-installer.sh | sh
```

This puts `quiver` (the command line) and `quiver-app` (the desktop app) in `~/.local/bin`. To update, run the same command again.

The first time `quiver-app` runs, it adds Quiver to your app launcher. To add it without opening the app, run `quiver desktop install`. To take it out of the launcher, run `quiver desktop remove`.

To uninstall, run `quiver uninstall`. It removes `quiver`, `quiver-app` and the launcher entry, and keeps your sets. To delete the sets, the sync settings and the keyring entries too, run `quiver uninstall --purge`.

To build from source instead:

```sh
cargo install --path crates/quiver
```

### Releasing

Push a version tag, for example `git tag v1.0.0 && git push origin v1.0.0`. The `Release` workflow builds both architectures with [dist](https://opensource.axo.dev/cargo-dist/) and publishes a GitHub Release with the tarballs, checksums and the installer. After changing `dist-workspace.toml`, run `dist generate` to refresh `.github/workflows/release.yml`.

## Usage

```sh
quiver add Operations https://grafana.example.com status.example.com   # https:// is added when missing
wl-paste | quiver add Reading          # or paste a list, then press Ctrl-D
quiver list
quiver open Operations            # opens in the current default browser
quiver open Operations --browser zen
quiver capture Research           # saves the tabs of an open browser window as a new set
quiver capture Research --browser zen --window 2
```

- `quiver add` creates the set, or appends to it if it already exists.
- With no URLs on the command line, `quiver add` reads them from stdin. URLs can be separated by spaces or newlines, and `#` starts a comment.
- `quiver capture` reads the browser's own session file and never writes to it. Firefox, Zen and Brave are supported. Brave's `--profile` takes the profile's display name or its directory name, such as `Default`. Brave saves page titles late, so some tabs may be saved without a title. When several windows are open it lists them: pick one with `--window <number>`. Only web and file pages are saved.
- In the desktop app (`cargo run -p quiver --bin quiver-app`), **Capture window** does the same with the default browser. With several windows open it lists them so you can pick one. The set is named after the window, with a number added when that name is taken.
- **Delete** in the app's editor removes a set after you confirm it.
- For a fast app, run it with `cargo run --release -p quiver --bin quiver-app`. To see where render time goes, add `--features hotpath`. The report prints when the window closes.
- Set names are not case-sensitive.
- Sets are stored in `$XDG_DATA_HOME/quiver/quiver.db`.

Quiver finds the default browser again on every launch, so changing it needs no Quiver setting.

## Hyprland

Bind a set to a key:

```ini
bind = SUPER, O, exec, quiver open Operations
```

Pick a set from a menu with rofi:

```ini
bind = SUPER SHIFT, O, exec, quiver list --names | rofi -dmenu -i -p Quiver | xargs -r -d '\n' quiver open
```

Or with walker:

```ini
bind = SUPER SHIFT, O, exec, quiver list --names | walker --dmenu | xargs -r -d '\n' quiver open
```

## Zen: recommended settings

Zen needs two settings to open a set in one clean window:

- `zen.window-sync.enabled` set to `false` in `about:config`. Otherwise every window mirrors the same tab list.
- Links from other apps routed to the most recent space instead of a "little window": `{"defaultRouteExternal":"most-recent-space"}` in the profile's `zen-space-routing.jsonlz4`. Otherwise the extra tabs open as pop-ups.

Quiver never changes your browser profiles. Without these settings, the tabs still open, but some land in pop-up windows. See [docs/spikes/browser-cli.md](docs/spikes/browser-cli.md) for details.

On Hyprland, Quiver waits until the new Zen window has focus before it adds the other tabs. Elsewhere it waits a fixed 1.5 s.

## Sync

Sync is off by default, and with it off Quiver makes no network connections. To sync between your devices, run your own relay, enter it under **Settings → Sync**, and pair the devices. See [docs/self-host-relay.md](docs/self-host-relay.md).

## License

Quiver is free software under the [GNU General Public License v3.0 or later](LICENSE).
