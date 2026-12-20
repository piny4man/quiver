<p align="center"><img src="crates/quiver-app/assets/icons/256.png" width="128" height="128" alt="Quiver logo"></p>

# Quiver

Quiver saves sets of browser tabs and opens each set in one new window of your browser. It works on Linux with Brave, Zen and Firefox, installed normally or as a Flatpak. It runs the browser's own command line, so it needs no browser extension.

- Save a set by pasting URLs or by capturing an open browser window.
- Open a set from the desktop app, the command line, or a key binding.
- Sync your sets between your devices through a relay you run yourself. Sync is optional.

## Install

On Linux (x86_64 or aarch64), run:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/piny4man/quiver/releases/latest/download/quiver-installer.sh | sh
```

This puts `quiver` (the command line) and `quiver-app` (the desktop app) in `~/.local/bin`. To update, run the same command again.

The first time `quiver-app` runs, it adds Quiver to your app launcher.

To uninstall, run `quiver uninstall`. It removes both programs and the launcher entry, and keeps your sets. To delete your sets, sync settings and keyring entries too, run `quiver uninstall --purge`.

To build from source instead, install Rust and run:

```sh
cargo install --path crates/quiver
```

## Quick start

### In the app

1. Open **Quiver** from your app launcher, or run `quiver-app`.
2. Press **Capture window** to save the tabs of an open browser window. Or press **New set** (`Ctrl+N`), name it, and add URLs one by one.
3. Select a set and press **Open** (`Ctrl+O`). Its tabs open in one new browser window.

Edits save on their own. `Ctrl+F` searches your sets and `Esc` cancels.

### On the command line

```sh
quiver add Operations https://grafana.example.com status.example.com
quiver capture Research          # save the tabs of an open browser window
quiver list
quiver open Operations
```

## Capture a window

`quiver capture <name>` and **Capture window** in the app read your browser's session file and save the tabs of one window as a new set. They never write to the session file. Firefox, Zen and Brave are supported.

When several windows are open, Quiver lists them so you can pick one. See [Browsers](docs/browsers.md#capture) for profiles and other details.

## Sync

Sync is off by default. While it is off, Quiver makes no network connections.

To sync between your devices, run your own relay, enter it under **Settings → Sync** on each device, and pair the devices with a one-time ticket. See [Self-host a relay](docs/self-host-relay.md).

## Browsers

A set opens in the browser you pass with `--browser`, else in the browser the set is pinned to, else in your system's default browser. Quiver looks up the default browser on every launch.

On Zen 1.25 or later, you don't need to change any Zen setting. See [Browsers](docs/browsers.md) for older Zen versions, unsupported default browsers and the `xdg-open` option.

## Command-line reference

Set names are not case-sensitive. Sets are stored in `$XDG_DATA_HOME/quiver/quiver.db`, usually `~/.local/share/quiver/quiver.db`.

### `quiver list`

Lists your sets with their tab counts. `--names` prints only the names, one per line, for pickers such as rofi.

### `quiver open <name>`

Opens every tab of a set in one new browser window. `--browser brave|zen|firefox` uses that browser this time, instead of the set's own or the default one.

### `quiver add <name> [urls]...`

Adds URLs to a set, and creates the set if it does not exist. `https://` is added when a URL has no scheme.

With no URLs on the command line, it reads them from stdin. URLs can be separated by spaces or newlines, and `#` starts a comment:

```sh
wl-paste | quiver add Reading
quiver add Reading               # then paste a list and press Ctrl-D
```

### `quiver capture <name>`

Saves the tabs of an open browser window as a new set.

- `--browser brave|zen|firefox` reads that browser instead of the default one, and pins the set to it.
- `--profile <profile>` reads that profile instead of the one used last, and pins the set to it. For Brave, give the profile's display name or its directory name, such as `Default`.
- `--window <number>` picks a window from the list Quiver prints when several are open.

### `quiver pair [ticket]`

Pairs this device with another one, for sync. Without a ticket, it prints one and waits for the other device. With a ticket, it joins the device that printed it. Close the app first, because the app and the command line share one device id.

### `quiver desktop install` and `quiver desktop remove`

Adds Quiver to the app launcher, or takes it out. The app adds itself when it starts, so you rarely need `install`.

### `quiver uninstall`

Removes `quiver`, `quiver-app` and the launcher entry, and keeps your sets. `--purge` also deletes the sets, the sync settings, and the relay token and device key in the keyring.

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

## More docs

- [Docs index](docs/README.md)
- [Changelog](CHANGELOG.md)

## Development

Quiver is a Rust workspace. The desktop app uses [Freya](https://freyaui.dev). See [AGENTS.md](AGENTS.md) for the layout and the performance checks.

```sh
cargo run --release -p quiver --bin quiver-app   # the app, built for speed
cargo test --workspace
cargo bench-gui                                  # GUI timings with a 500-tab set
```

To see where render time goes in the app, add `--features hotpath`. The report prints when the window closes.

### Releasing

1. In [CHANGELOG.md](CHANGELOG.md), rename **Unreleased** to the new version and today's date.
2. Set the same version in the root `Cargo.toml`.
3. Merge, then push a version tag, for example `git tag v1.0.0 && git push origin v1.0.0`.

The `Release` workflow builds both architectures with [dist](https://opensource.axo.dev/cargo-dist/), and publishes a GitHub Release with the tarballs, checksums, the installer, and the changelog section as release notes. After changing `dist-workspace.toml`, run `dist generate` to refresh `.github/workflows/release.yml`.

## License

Quiver is free software under the [GNU General Public License v3.0 or later](LICENSE).
