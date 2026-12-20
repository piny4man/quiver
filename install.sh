#!/bin/sh
# Installs Quiver, or updates it, and adds it to the app launcher.
#
#   curl -LsSf https://raw.githubusercontent.com/piny4man/quiver/main/install.sh | sh
#
# It runs the release installer, which puts `quiver` and `quiver-app` in
# ~/.local/bin, then `quiver desktop install`, which the release installer
# cannot do. When the latest version is already installed it only refreshes
# the launcher entry.
#
# QUIVER_INSTALL_DIR    where the binaries go (default ~/.local/bin)
# QUIVER_DOWNLOAD_URL   where the release installer is downloaded from

set -eu

download_url="${QUIVER_DOWNLOAD_URL:-https://github.com/piny4man/quiver/releases/latest/download}"
install_dir="${QUIVER_INSTALL_DIR:-$HOME/.local/bin}"

fail() {
    echo "quiver install: $*" >&2
    exit 1
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then
        wget -q "$1" -O "$2"
    else
        fail "needs curl or wget"
    fi
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

installer="$tmp/quiver-installer.sh"
download "$download_url/quiver-installer.sh" "$installer" ||
    fail "could not download $download_url/quiver-installer.sh"

latest=$(sed -n 's/^APP_VERSION="\(.*\)"$/\1/p' "$installer")
[ -n "$latest" ] || fail "the release installer has no version"

installed=""
if [ -x "$install_dir/quiver" ]; then
    installed=$("$install_dir/quiver" --version 2>/dev/null | cut -d' ' -f2) || installed=""
fi

if [ "$installed" = "$latest" ]; then
    echo "Quiver $latest is already the latest version."
else
    if [ -n "$installed" ]; then
        echo "Updating Quiver from $installed to $latest."
    else
        echo "Installing Quiver $latest."
    fi
    QUIVER_INSTALL_DIR="$install_dir" sh "$installer"
fi

"$install_dir/quiver" desktop install
