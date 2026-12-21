<p align="center"><img src="crates/quiver-app/assets/icons/256.png" width="128" height="128" alt="Quiver logo"></p>

# Quiver

Quiver saves sets of browser tabs and opens each set in one new window of your browser. It works on Linux with Brave, Zen and Firefox, installed normally or as a Flatpak. It runs the browser's own command line, so it needs no browser extension.

- Save a set by pasting URLs or by capturing an open browser window.
- Open a set from the desktop app, the command line, or a key binding.
- Sync your sets between your devices through a relay you run yourself. Sync is optional.

## Install

On Linux (x86_64 or aarch64), run:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://raw.githubusercontent.com/piny4man/quiver/main/install.sh | sh
```

This puts `quiver` (the command line) and `quiver-app` (the desktop app) in `~/.local/bin`, and adds Quiver to your app launcher.

To update, run `quiver update`, or the same command again. If you already have the latest version, it only refreshes the launcher entry.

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

Paired devices form a sync group. To add a device, pair it with any one member, and it syncs with every member from then on, even ones that were off while it paired. Removing a device under **Devices** removes it on every member.

Devices don't need to be on at the same time. With the optional change queue, which you run next to the relay, a device leaves its changes there when no other device is on, and the others collect them when they start. The queue holds only sealed changes it can't read. Edit a set on one device, then open another, and the next sync merges both. Changes to different parts of a set are combined: a tab added on each device keeps both tabs, and a rename on one device keeps a colour change made on the other. If two devices change the same thing differently, such as two different names, the set has a conflict. Each device shows its own version until you settle it once, in the app or with `quiver conflicts`. Every device then shows the version you chose. In the app, a set with a conflict is marked in the list. Press **Resolve** and pick **Keep mine**, **Keep theirs** or **Keep both**. Keep both saves the other device's version as a new set.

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

### `quiver conflicts`

Lists sets that two devices changed differently, with both values, such as two different names or a set deleted on one device and edited on another.

`quiver conflicts resolve <id>` settles every conflict of one set, on every device. Give the id from the list, or its start, and one of:

- `--mine` keeps this device's version.
- `--theirs` keeps the other device's version. For a set deleted here, this brings it back.
- `--both` keeps this device's version and saves the other as a new set.

### `quiver desktop install` and `quiver desktop remove`

Adds Quiver to the app launcher, or takes it out. The installer and the app both add it, so you rarely need `install`.

### `quiver update`

Updates Quiver to the latest release and refreshes the launcher entry. It runs the install script, so it needs `curl` or `wget`.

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

## Contributing

To build Quiver, run the checks or cut a release, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Quiver is free software under the [GNU General Public License v3.0 or later](LICENSE).
