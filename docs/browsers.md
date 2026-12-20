# Browsers

Quiver opens a set by running the browser's own command line. It needs no browser extension, and it never changes your browser profiles.

## Supported browsers

| Browser | Open a set | Capture a window | Flatpak |
| --- | --- | --- | --- |
| Brave | Yes | Yes | Yes |
| Firefox | Yes | Yes | Yes |
| Zen | Yes | Yes | Yes |

**Settings → Browsers** in the app shows which of them are installed. The set editor offers only the installed ones.

## Which browser opens a set

1. The browser you pass with `quiver open --browser`.
2. Otherwise, the browser the set is pinned to. Pick it in the app's editor, or capture with `quiver capture --browser`.
3. Otherwise, your system's default browser. Quiver looks it up again on every launch, so when you change your default browser you don't need to change anything in Quiver.

If the default browser is not one Quiver supports, or there is no default browser, the set opens in the first supported browser that is installed. To hand it to the system instead, turn on **Open other browsers with xdg-open** under **Settings → Browsers**. `xdg-open` opens each tab on its own, so the tabs may not share one window.

## Zen

On Zen 1.25 or later, you don't need to change any Zen setting:

- Tabs from other apps would normally open in Little Zen pop-ups. Quiver routes them past Little Zen.
- When Zen is already open, the set gets its own window, which window sync leaves alone.

On older Zen versions, set `zen.window-sync.enabled` to `false` in `about:config`. Otherwise every window mirrors the same tab list.

Zen and Firefox need one command per tab, so Quiver waits for the new window before adding the other tabs. On Hyprland it waits until the new window has focus. Elsewhere it waits a fixed 1.5 seconds.

For the details behind these choices, see [the browser command-line notes](spikes/browser-cli.md).

## Capture

`quiver capture` and **Capture window** in the app read the browser's session file. They never write to it.

- Only web pages and local files are saved.
- When several windows are open, Quiver lists them. Pick one with `--window <number>`, or click it in the app.
- Firefox and Zen: `--profile` picks a profile. Without it, Quiver reads the profile used last.
- Brave: `--profile` takes the profile's display name or its directory name, such as `Default`. Brave saves page titles late, so some tabs may be saved without a title.
- In the app, the set is named after the window. A number is added when that name is taken.
