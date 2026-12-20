# Spike: browser command lines and default-browser detection (NUKE-252)

Tested 2026-12-12 on an Arch desktop running Hyprland (Wayland). Each test used a throwaway profile and local pages titled Q1–Q5. Results were checked with `hyprctl clients` and screenshots.

## Default browser detection

| Source | Result | Notes |
|---|---|---|
| `xdg-settings get default-web-browser` | `brave-browser.desktop` | xdg-utils 1.2.1. Works on Hyprland. |
| `xdg-mime query default x-scheme-handler/https` | `brave-browser.desktop` | Same answer. No shell-out needed if we parse mimeapps.list. |
| `~/.config/mimeapps.list` | `x-scheme-handler/http(s)=brave-browser.desktop` | Fallback chain: `$XDG_CONFIG_HOME`, then `$XDG_CONFIG_DIRS`, then `$XDG_DATA_DIRS/applications`. |

To identify the browser, resolve the `.desktop` id to its file and read `Exec=`. Match the binary name (`brave`, `zen-bin`, `firefox`, `chromium`, …) to an adapter.

`Exec=` lines must be preserved, not rebuilt:

- `brave-browser.desktop`: `Exec=brave --ozone-platform=wayland %U`. Keep the extra flags.
- `zen.desktop`: `Exec=/opt/zen-browser-bin/zen-bin %u`. `%u` takes one URL only, so the adapter calls the binary directly with its own arguments.

## Installed here

- Brave 1.101.63 (Chromium 159), native, `/opt/brave-bin/brave`
- Zen 1.26b (Firefox-based), native, `/opt/zen-browser-bin/zen-bin`
- Firefox Developer Edition 163.0b3, native, `/usr/lib/firefox-developer-edition/firefox` (tested 2026-12-13). It stands in for Firefox.
- Flatpak browsers are not a requirement and were not tested.

## Adapter table (Spec v0)

| | Brave / Chromium family | Zen (Firefox family) | Firefox |
|---|---|---|---|
| Open a set in one new window | `brave --new-window u1 u2 u3` | Not possible in one call by default (see below). Use a sequence: `zen-bin --new-window uN`, wait for the window, then `zen-bin --new-tab u(N-1)` … `--new-tab u1`. | Not possible in one call. Use a sequence: `firefox --new-window u1`, wait for the window, then `--new-tab u2` … `--new-tab uN`. |
| Tab order | Kept as given, first tab active | `--new-tab` inserts at the top, so pass the URLs in reverse. | `--new-tab` appends at the end, so pass the URLs in order. |
| Cold start vs already running | Same behaviour. When running, prints "Opening in existing browser session." and returns in ~50 ms. | Same behaviour. When running, returns in ~130 ms. | Same behaviour with the sequence. |
| Select a profile | `--profile-directory=<dir>`. Works on a running instance. **Creates the profile if it is missing**, so validate first against `Local State` → `profile.info_cache`. The directory name is not the display name (e.g. `Default` = "Personal"). | `-P <name>` or `--profile <path>`. Profiles are listed in `~/.zen/profiles.ini`. | `-P <name>` or `--profile <path>`. Both work, cold and running. |
| Containers / workspaces | No CLI option. | No CLI option for Zen workspaces. | No CLI option for containers. |
| Noise | stderr: zygote "Broken pipe" lines. Discard stderr. | Discard stderr. | Discard stderr. |

### Firefox: one URL per `--new-window`

Firefox's `--new-window` takes exactly one URL. With `--new-window A B C`:

- Cold start: A opens in one window, and B and C open together in a second window.
- Already running: the same split. That is two new windows, not one.

The sequence `--new-window A`, wait for the new window to be focused, then `--new-tab B` and `--new-tab C` gives one new window with A B C in order. Windows that were already open get no tabs. This holds on a cold start, with Firefox already running (two existing windows), and with `-P <name>`. Results were checked in the session file (`sessionstore-backups/recovery.jsonlz4`).

### Zen quirks (why the plain call fails)

1. **Little Zen windows.** By default, external URLs go to the route `little-window`. The value comes from `getDefaultExternalRoute()` in `ZenSpaceRoutingManager.sys.mjs`: `defaultRouteExternal ?? "little-window"`, read from the profile file `zen-space-routing.jsonlz4`. Real profiles have no such file. Result: `--new-window a b c` puts `a` in a normal window and `b` and `c` in popup windows.
   - With `{"defaultRouteExternal":"most-recent-space"}`, everything goes into one normal window.
   - Quiver must **not** write this file into the user's profile. It is a user setting. Document it as a recommended setting instead.
2. **Window sync.** `zen.window-sync.enabled` (default `true`) mirrors the tab list across windows. A "new window with only this set" is impossible while it is on.
   - With it off, the extra URLs of a single call go to the most recent window, not the new one. That is why the sequenced call is needed.
3. **Tab insertion order.** Zen puts new tabs at the top (`zen.view.show-newtab-button-top`). The window's own first tab stays at the bottom. So the window opens with the last URL, and the tabs are added from last to first. When that pref is `false`, new tabs go last, so Quiver opens the first URL and adds the rest in order. Quiver reads the pref from the set's profile's `prefs.js`, or else from the profile whose `prefs.js` was written last.

### Sequenced Zen recipe

Requires window sync off and the most-recent-space route:

```sh
zen-bin --profile P --new-window u3      # window holds Q3
# wait until the new window is focused (poll hyprctl / sleep ~1s)
zen-bin --profile P --new-tab u2
zen-bin --profile P --new-tab u1         # result: Q1 Q2 Q3
```

Tested with window u1, then `--new-tab` u3 and u2 (1.5 s sleep). The new window held only Q2 Q3 Q1, and the earlier windows were untouched. That confirms the insertion rule; the exact order above follows from it.

End-to-end check, 2026-12-13, with both prefs set in a throwaway profile: cold start and already running (two marker windows) both gave one new window with A B C in order, and the marker windows were unchanged. Each Zen window also holds a hidden empty tab (`zenIsEmpty: true` in the session file); it is Zen's own and is not a tab of the set.

### Little Zen (Zen 1.25 and later, NUKE-284)

Zen 1.25 made Little Zen, a small pop-up window, the default route for links from other apps (the setting "Links from other apps open in Little Zen"). Every `--new-tab` URL goes through that route, so the recipe above put all tabs but the first in Little Zen windows.

`--data <data: URL>` skips the route. In Zen's `handURIToExistingBrowser` patch, `handleExternalUri` is not called when `forceAllowDataURI` is set, and only `--data` sets it. The flag exists in Zen 1.24 (Firefox 159) and later.

So Quiver opens each tab after the first with `--data`, as a page that replaces itself with the tab's URL: `<script>location.replace("<url>")</script>`, percent-encoded. `location.replace` leaves no `data:` entry in the tab's history.

Checked 2026-12-20 on Zen 1.27b, with a throwaway profile and the Little Zen setting on:

- With Zen already running, `--new-tab` put Q2 and Q1 in two Little Zen windows. With `--data`, one new normal window held Q1 Q2 Q3 in order, each with one history entry, and no Little Zen window opened.
- On a cold start, one window held exactly Q1 Q2 Q3.
- Window sync (quirk 2) still copies the other windows' tabs into the new window while it is on.

### Unsynced window (Zen 1.25 and later, NUKE-286)

`--blank-window [<url>]` opens a window with `_zenStartupSyncFlag = 'unsynced'`. `ZenWindowSync.sys.mjs` then leaves it out of window sync, so it holds only its own tabs. The flag is in Zen's `BrowserContentHandler-sys-mjs.patch` since 1.25.

A `--blank-window` window that is what starts Zen is never written to the session file, so the set is lost on restart. So Quiver uses `--blank-window` for the first tab only when `hyprctl clients` shows a Zen window (class `zen…` or `app.zen_browser.zen`). Otherwise, and without Hyprland, it uses `--new-window`. With no Zen window open, there is nothing for window sync to copy in.

Checked 2026-12-20 on Zen 1.27b, throwaway profile, window sync and Little Zen on:

- Zen already running: the set's window held exactly Q1 Q2 Q3 in order. The open window kept only its own tabs. After a restart both windows came back, still separate.
- Cold start with `--blank-window`: one window with Q1 Q2 Q3, but the session file stayed empty, and after a restart only Zen's welcome tabs came back.
- Cold start with `--new-window`: Q1 Q2 Q3, saved, and back after a restart.

The wait is fragile. v0 should poll for the window, with a timeout, and fall back to "open all, accept Little Zen".

## Decision

- **Brave/Chromium: GO.** It is one call and fully meets the spec.
- **Zen: GO, degraded.** v0 ships the sequenced recipe and puts the two Zen prefs on a "recommended settings" help page. Without those prefs, the set still opens, but in popups or synced windows. Do not edit user profiles. Since NUKE-284 the tabs after the first go through `--data`, so they no longer open in Little Zen. Since NUKE-286, when Zen is already open, the first tab goes through `--blank-window`, so window sync no longer copies other windows' tabs into the set's window. Each `--data` page also carries a refresh after one second and a link to its URL, in case its script does not run: a user once saw a tab stay on the page.
- **Firefox: GO, sequenced.** One window needs the sequence `--new-window u1`, wait, then `--new-tab u2` … `uN` in order. A single `--new-window u1 u2 u3` call splits the set across two windows. Tested with Firefox Developer Edition.
- **Flatpak: out of scope.** Not a requirement.
- Detection uses mimeapps.list parsing, with `xdg-settings` as a fallback.
