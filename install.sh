#!/bin/sh
# Installs Kaizen (kaizen-server and the kaizen CLI) from GitHub releases and
# sets the server up as a service that starts at boot.
#
#   curl -fsSL https://raw.githubusercontent.com/sherstyukzp/kaizen-rs/main/install.sh | sh
#
# Options (as arguments after `sh -s --`, or environment variables):
#   --cli-only        KAIZEN_CLI_ONLY=1    install the binaries, no service
#   --version vX.Y.Z  KAIZEN_VERSION       a specific release (default: latest)
#   --prefix DIR      KAIZEN_PREFIX        where binaries go (default: /usr/local/bin,
#                                          or ~/.local/bin without sudo)
set -eu

REPO="sherstyukzp/kaizen-rs"
VERSION="${KAIZEN_VERSION:-latest}"
PREFIX="${KAIZEN_PREFIX:-}"
CLI_ONLY="${KAIZEN_CLI_ONLY:-0}"

while [ $# -gt 0 ]; do
    case "$1" in
        --cli-only) CLI_ONLY=1 ;;
        --version) VERSION="$2"; shift ;;
        --prefix) PREFIX="$2"; shift ;;
        -h|--help) sed -n '2,13p' "$0" 2>/dev/null || true; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "needs $1"; }

detect_target() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Linux)
            case "$arch" in
                x86_64|amd64) echo x86_64-unknown-linux-musl ;;
                aarch64|arm64) echo aarch64-unknown-linux-musl ;;
                armv7l|armv8l) echo armv7-unknown-linux-musleabihf ;;
                armv6l) die "ARMv6 (Pi 1, Pi Zero W) is not supported; Pi Zero 2 W and newer work" ;;
                *) die "unsupported CPU: $arch" ;;
            esac ;;
        Darwin)
            case "$arch" in
                arm64) echo aarch64-apple-darwin ;;
                x86_64) echo x86_64-apple-darwin ;;
                *) die "unsupported CPU: $arch" ;;
            esac ;;
        *) die "unsupported system: $os (on Windows, download the .zip from the releases page)" ;;
    esac
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https' -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        die "needs curl or wget"
    fi
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
    else shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

SUDO=""
if [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1; then SUDO="sudo"; fi

if [ -z "$PREFIX" ]; then
    if [ "$(id -u)" -eq 0 ] || [ -n "$SUDO" ]; then PREFIX=/usr/local/bin; else PREFIX="$HOME/.local/bin"; fi
fi
case "$PREFIX" in
    "$HOME"/*) SUDO="" ;;
esac

need tar
target=$(detect_target)
asset="kaizen-$target.tar.gz"
if [ "$VERSION" = latest ]; then
    base="https://github.com/$REPO/releases/latest/download"
else
    base="https://github.com/$REPO/releases/download/$VERSION"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

say "Downloading Kaizen ($VERSION, $target)..."
download "$base/$asset" "$tmp/$asset"
download "$base/SHA256SUMS" "$tmp/SHA256SUMS"
want=$(grep " $asset\$" "$tmp/SHA256SUMS" | cut -d' ' -f1)
[ -n "$want" ] || die "$asset is not in SHA256SUMS"
[ "$(sha256 "$tmp/$asset")" = "$want" ] || die "checksum mismatch for $asset"

tar -xzf "$tmp/$asset" -C "$tmp"
$SUDO mkdir -p "$PREFIX"
for bin in kaizen-server kaizen; do
    $SUDO install -m 0755 "$tmp/$bin" "$PREFIX/$bin"
done
say "Installed kaizen-server and kaizen to $PREFIX"
case ":$PATH:" in
    *":$PREFIX:"*) ;;
    *) say "Add $PREFIX to your PATH to run them by name." ;;
esac

if [ "$CLI_ONLY" = 1 ]; then
    say "Sign in to a server with:  kaizen pair <server> <code>"
    exit 0
fi

if [ "$(uname -s)" = Darwin ]; then
    "$PREFIX/kaizen-server" install
    as=""
else
    if [ "$(id -u)" -eq 0 ] || [ -n "$SUDO" ]; then
        $SUDO "$PREFIX/kaizen-server" install
        as="$SUDO "
    else
        "$PREFIX/kaizen-server" install --user
        as=""
    fi
fi

say ""
say "Next steps:"
say "  ${as}kaizen-server user add --email you@example.com   # first account is the admin"
say "  ${as}kaizen-server pair                                # QR code for the phone app"
say "  ${as}kaizen-server status"
