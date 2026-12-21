# Changelog

All notable changes to Quiver are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and Quiver uses [Semantic Versioning](https://semver.org/).

The release workflow uses the section for the tagged version as the GitHub Release notes. Before you tag a release, rename **Unreleased** to the version and date.

## [Unreleased]

## [1.2.1] - 2026-12-21

### Added

- The change queue answers `/healthz` without the token, for health checks. The image now includes `curl`, so platforms such as Coolify can run the check inside the container.
- The self-host guide explains how to add the queue in Coolify when the relay runs there as its own application.

## [1.2.0] - 2026-12-21

### Added

- The change queue syncs devices that are not on at the same time. Run `quiver-queue` next to your relay and enter its URL under **Settings → Sync → Queue**. When no other device is on, a device leaves its changes in the queue, and the others collect and merge them when they start. Each change is sealed for each member with that member's key, so the queue can't read your sets. An entry is deleted once every member has collected it, and expires after 90 days. See [Self-host a relay](docs/self-host-relay.md#run-the-change-queue).
- Releases publish the change queue as a Docker image, `ghcr.io/piny4man/quiver-queue`, for amd64 and arm64, and as a Linux archive. `deploy/compose.yaml` runs the relay and the queue together with one token.
- **Devices** shows when this device last synced with the change queue, or why it couldn't. `quiver peer sync` syncs with the queue first.
- Paired devices form a sync group. Pair a new device with any one member, and it joins the whole group: it syncs with every member, including members that were off while it paired. Only the new device and the one you pair it with need to be on.
- Every device lists every member under **Devices**.
- The group shares a key that only members hold. A device that has not heard of a new member yet lets it sync when it proves it holds the key.

### Changed

- **Remove** under **Devices** now removes the device on every member and changes the group key, so the removed device can't sync or get new changes. Pairing it again brings it back.
- Devices that were already paired form a group on their first sync after the update. You don't need to pair again.
- Sync now reaches all members at once, so a member that is off no longer delays the others.
- The sync protocol is now version 3 and pairing version 2. Update Quiver on every device: a device on an older version can't sync or pair with a newer one.

## [1.1.0] - 2026-12-21

### Added

- Sync merges sets. Devices no longer need to be on together: edit sets on one device, then open another, and the next sync combines both. Tabs added on each device are all kept, and changes to different parts of a set, such as a rename and a colour, are combined.
- When two devices change the same thing differently, the set has a conflict. Each device shows its own version until it is settled. `quiver conflicts` lists conflicts, and `quiver conflicts resolve <id> --mine|--theirs|--both` settles one on every device. In the app, a set with a conflict is marked, and **Resolve** offers keep mine, keep theirs or keep both.

### Changed

- The sync protocol is now version 2. Update Quiver on every device: a device on an older version can't sync with a newer one.
- A deleted set keeps its tabs, so a conflict can bring it back.

## [1.0.1] - 2026-12-20

### Added

- `quiver update` updates Quiver to the latest release.

### Fixed

- The install command now adds Quiver to the app launcher. Before, Quiver appeared in launchers only after `quiver-app` had run once. The README now installs with `install.sh`, which runs the release installer and then `quiver desktop install`. Run it again to update; it says which version it updates from and to.

## [1.0.0] - 2026-12-20

First stable release.

### Added

- Quiver adds itself to the app launcher, with its icon, the first time `quiver-app` runs. `quiver desktop install` and `quiver desktop remove` add or remove the launcher entry by hand.
- `quiver uninstall` removes both programs and the launcher entry. Your sets stay unless you add `--purge`.
- New logo, and an app theme built from its colours.
- A welcome screen for new users, which names the browsers that capture supports.
- Search for a set in the sidebar. Keyboard shortcuts: `Ctrl+N` new set, `Ctrl+F` search, `Ctrl+O` open, `Ctrl+S` save, `Esc` to cancel.
- The sidebar shows when sync is running, when it last finished, and when it failed.
- A Settings page with three sections: Sync, Browsers and About. About shows the version, the license and the data folder.
- The Browsers section lists the supported browsers that are installed. The set editor offers only those.
- An option to hand sets for unsupported browsers to `xdg-open`. It is off by default.

### Changed

- Edits to a set save on their own.
- Messages show inline, next to what they are about, and capture runs in the background.
- Removing the relay token asks for confirmation first.
- The set editor and the device list use the same layout.
- When the default browser isn't supported, a set opens in the first supported browser that is installed, not through `xdg-open`. The new option brings back `xdg-open`.

### Fixed

- Zen 1.25 and later: tabs no longer open in Little Zen pop-ups.
- Zen 1.25 and later: when Zen is already open, a set opens in its own window, in order, and window sync no longer copies other tabs into it.
- Sync keeps a merge when the other device closes the connection before confirming it.

## [0.1.0] - 2026-12-20

First release.

### Added

- Save sets of tabs and open each set in one new window of the default browser: Brave, Zen or Firefox, installed normally or as a Flatpak.
- The `quiver` command line: `list`, `open`, `add`, `capture` and `pair`.
- Capture an open Firefox, Zen or Brave window as a set, from the command line or the app.
- The `quiver-app` desktop app, built with Freya. It lists, edits, opens, captures and deletes sets, and stays fast with hundreds of tabs.
- Optional sync between your devices over your own relay, with one-time pairing tickets. The relay token is kept in the system keyring.
- Linux builds for x86_64 and aarch64, with a one-line installer.

[Unreleased]: https://github.com/piny4man/quiver/compare/v1.2.1...HEAD
[1.2.1]: https://github.com/piny4man/quiver/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/piny4man/quiver/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/piny4man/quiver/compare/v1.0.1...v1.1.0
[1.0.1]: https://github.com/piny4man/quiver/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/piny4man/quiver/compare/v0.1.0...v1.0.0
[0.1.0]: https://github.com/piny4man/quiver/releases/tag/v0.1.0
