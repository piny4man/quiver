# Brand

## The mark

Three nested arrowheads leave the quiver's opening, the quarter circle in the bottom-left corner. The arrowheads have square corners and ends, and the group sits in the centre of the tile.

| File | Use |
| --- | --- |
| `crates/quiver-app/assets/icons/dev.pinya.Quiver.svg` | The logo. The source for 48 px and up. |
| `crates/quiver-app/assets/icons/small.svg` | The logo for 16 and 32 px: thicker strokes on the 16 px grid, so each arrowhead keeps its colour. |
| `crates/quiver-app/assets/icons/{16..512}.png` | Rendered icons, for app launchers and the X11 window icon. |

After you change either SVG, run `crates/quiver-app/assets/icons/render.sh` (it needs `rsvg-convert`). A test fails when a PNG does not show the palette below.

## Palette

| Name | Hex | Use |
| --- | --- | --- |
| Tile | `#18181b` | The icon's background. It matches the app's dark theme. |
| Opening | `#ede6d6` | The quiver's opening. |
| Red | `#ff3d2e` | The innermost arrowhead. |
| Yellow | `#ffc400` | The middle arrowhead. |
| Cyan | `#00d2ff` | The outer arrowhead. |

The three arrow colours are accents. Use them together, in this order, and on a dark background.

## Rules

- Keep the mark on its dark tile. Don't recolour the arrowheads.
- Don't round the arrowheads' corners or ends.
- Leave at least 1/8 of the icon's width clear around it.
