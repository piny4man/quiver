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
- Firefox and Flatpak browsers are not installed, so they were **not tested**.

## Adapter table (Spec v0)

| | Brave / Chromium family | Zen (Firefox family) |
|---|---|---|
| Open a set in one new window | `brave --new-window u1 u2 u3` | Not possible in one call by default (see below). Use a sequence: `zen-bin --new-window uN`, wait for the window, then `zen-bin --new-tab u(N-1)` … `--new-tab u1`. |
| Tab order | Kept as given, first tab active | `--new-tab` inserts at the top, so pass the URLs in reverse. |
| Cold start vs already running | Same behaviour. When running, prints "Opening in existing browser session." and returns in ~50 ms. | Same behaviour. When running, returns in ~130 ms. |
| Select a profile | `--profile-directory=<dir>`. Works on a running instance. **Creates the profile if it is missing**, so validate first against `Local State` → `profile.info_cache`. The directory name is not the display name (e.g. `Default` = "Personal"). | `-P <name>` or `--profile <path>`. Profiles are listed in `~/.zen/profiles.ini`. |
| Containers / workspaces | No CLI option. | No CLI option for Zen workspaces. |
| Noise | stderr: zygote "Broken pipe" lines. Discard stderr. | Discard stderr. |

### Zen quirks (why the plain call fails)

1. **Little Zen windows.** By default, external URLs go to the route `little-window`. The value comes from `getDefaultExternalRoute()` in `ZenSpaceRoutingManager.sys.mjs`: `defaultRouteExternal ?? "little-window"`, read from the profile file `zen-space-routing.jsonlz4`. Real profiles have no such file. Result: `--new-window a b c` puts `a` in a normal window and `b` and `c` in popup windows.
   - With `{"defaultRouteExternal":"most-recent-space"}`, everything goes into one normal window.
   - Quiver must **not** write this file into the user's profile. It is a user setting. Document it as a recommended setting instead.
2. **Window sync.** `zen.window-sync.enabled` (default `true`) mirrors the tab list across windows. A "new window with only this set" is impossible while it is on.
   - With it off, the extra URLs of a single call go to the most recent window, not the new one. That is why the sequenced call is needed.
3. **Tab insertion order.** Zen puts new tabs at the top (`zen.view.show-newtab-button-top`). The window's own first tab stays at the bottom. So the window opens with the last URL, and the tabs are added from last to first.

### Sequenced Zen recipe

Requires window sync off and the most-recent-space route:

```sh
zen-bin --profile P --new-window u3      # window holds Q3
# wait until the new window is focused (poll hyprctl / sleep ~1s)
zen-bin --profile P --new-tab u2
zen-bin --profile P --new-tab u1         # result: Q1 Q2 Q3
```

Tested with window u1, then `--new-tab` u3 and u2 (1.5 s sleep). The new window held only Q2 Q3 Q1, and the earlier windows were untouched. That confirms the insertion rule; the exact order above follows from it.

The wait is fragile. v0 should poll for the window, with a timeout, and fall back to "open all, accept Little Zen".

## Decision

- **Brave/Chromium: GO.** It is one call and fully meets the spec.
- **Zen: GO, degraded.** v0 ships the sequenced recipe and puts the two Zen prefs on a "recommended settings" help page. Without those prefs, the set still opens, but in popups or synced windows. Do not edit user profiles.
- **Firefox and Flatpak: untested.** Firefox should behave like Zen without the Little Zen and sync quirks. Verify it on the laptop before claiming support.
- Detection uses mimeapps.list parsing, with `xdg-settings` as a fallback.
