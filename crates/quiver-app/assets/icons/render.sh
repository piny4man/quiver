#!/bin/sh
# Renders the PNG icons from the SVG. Run it after changing the logo.
# A small.svg, when present, is a simpler drawing used for 16 and 32 px.
# Needs rsvg-convert (librsvg) and optipng when installed.
set -eu
cd "$(dirname "$0")"

for size in 16 32 48 64 128 256 512; do
    source=dev.pinya.Quiver.svg
    if [ "$size" -le 32 ] && [ -f small.svg ]; then
        source=small.svg
    fi
    rsvg-convert --width "$size" --height "$size" "$source" --output "$size.png"
done

if command -v optipng >/dev/null; then
    optipng -quiet -o7 ./*.png
fi
