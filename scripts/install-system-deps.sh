#!/usr/bin/env bash
# Install OS-level dependencies required to build the Gnostor desktop app.
#
# Run once per machine. Requires sudo (Linux) or admin (macOS via brew).

set -euo pipefail

uname_s=$(uname -s)
case "$uname_s" in
  Linux)
    if ! command -v apt >/dev/null 2>&1; then
      echo "this script supports Debian/Ubuntu via apt. For other distros, install:"
      echo "  webkit2gtk-4.1, gtk+-3.0, libsoup-3.0, libayatana-appindicator3, librsvg2"
      exit 1
    fi
    echo "installing GTK/WebKit dev libraries for Tauri 2…"
    sudo apt-get update
    sudo apt-get install -y \
      libwebkit2gtk-4.1-dev \
      libgtk-3-dev \
      libayatana-appindicator3-dev \
      librsvg2-dev \
      libssl-dev \
      libsoup-3.0-dev \
      build-essential \
      curl \
      wget \
      file \
      pkg-config
    if [ "${WITH_LANCE:-0}" = "1" ]; then
      echo "installing protobuf-compiler for LanceDB…"
      sudo apt-get install -y protobuf-compiler
    fi
    ;;
  Darwin)
    if ! command -v brew >/dev/null 2>&1; then
      echo "Homebrew not found. Install from https://brew.sh first."
      exit 1
    fi
    echo "Tauri on macOS only needs Xcode CLT — ensuring it's installed…"
    xcode-select --install 2>/dev/null || true
    if [ "${WITH_LANCE:-0}" = "1" ]; then
      brew install protobuf
    fi
    ;;
  MINGW*|MSYS*|CYGWIN*)
    echo "On Windows, WebView2 runtime ships with Win10/11. Nothing else to install for the core build."
    echo "If you need LanceDB: choco install protoc (admin shell)."
    ;;
  *)
    echo "unsupported OS: $uname_s"
    exit 1
    ;;
esac

cat <<'NEXT'

system deps installed. Next:
  cd app-tauri/ui && npm install && cd ..
  cargo tauri dev      # or: cargo tauri build
NEXT
