#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"

case "$(uname -s)/$(uname -m)" in
  Darwin/arm64)
    platform=macos
    bun_target=darwin-aarch64
    version=$(sw_vers -productVersion)
    major=${version%%.*}
    minor=${version#*.}
    minor=${minor%%.*}
    if (( major < 13 || (major == 13 && minor < 3) )); then
      echo "The Metal engine requires macOS 13.3 or later."
      exit 1
    fi
    if ! xcode-select -p >/dev/null 2>&1; then
      xcode-select --install
      echo "Finish installing Apple's Command Line Tools, then reopen this installer."
      exit 1
    fi
    export MACOSX_DEPLOYMENT_TARGET=13.3
    ;;
  Linux/x86_64)
    platform=linux
    bun_target=linux-x64
    if ! command -v apt-get >/dev/null; then
      echo "This installer uses apt on x86-64 Ubuntu or Debian."
      exit 1
    fi
    sudo apt-get update
    sudo apt-get install -y build-essential pkg-config git curl unzip cmake perl nasm ca-certificates \
      libwebkit2gtk-4.1-dev libssl-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev patchelf
    ;;
  *)
    echo "Use an Apple Silicon Mac running natively, or an x86-64 Ubuntu or Debian machine."
    exit 1
    ;;
esac

root=$(pwd -P)
tools="$root/.build-tools"
mkdir -p "$tools/bin"
export CARGO_HOME="$tools/cargo" RUSTUP_HOME="$tools/rustup"
export PATH="$tools/bin:$CARGO_HOME/bin:$PATH"
export RUSTUP_TOOLCHAIN=1.100.1
if [[ ! -x "$CARGO_HOME/bin/rustup" ]]; then
  curl --fail --location --retry 3 https://sh.rustup.rs --output "$tools/rustup-init.sh"
  sh "$tools/rustup-init.sh" -y --no-modify-path --profile minimal --default-toolchain "$RUSTUP_TOOLCHAIN"
fi
"$CARGO_HOME/bin/rustup" toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal

if [[ ! -x "$tools/bin/bun" ]]; then
  url="https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-${bun_target}.zip"
  curl --fail --location --retry 3 "$url" --output "$tools/bun.zip"
  unzip -jo "$tools/bun.zip" '*/bun' -d "$tools/bin"
  chmod +x "$tools/bin/bun"
fi

if [[ "$platform" == macos ]] && ! command -v cmake >/dev/null; then
  cmake_archive=cmake-4.1.3-macos-universal
  curl --fail --location --retry 3 "https://github.com/Kitware/CMake/releases/download/v4.1.3/$cmake_archive.tar.gz" --output "$tools/cmake.tar.gz"
  tar -xzf "$tools/cmake.tar.gz" -C "$tools"
  export PATH="$tools/$cmake_archive/CMake.app/Contents/bin:$PATH"
fi

cd app
bun install --frozen-lockfile
if [[ "$platform" == macos ]]; then
  bun x --bun tauri build --config src-tauri/tauri.release.macos.conf.json --bundles app
  source_app="$root/target/release/bundle/macos/xync-svg.app"
  dest="$HOME/Applications/xync-svg.app"
  mkdir -p "$HOME/Applications"
  if [[ -e "$dest" ]]; then
    echo "An app already exists at $dest. Opening the newly built app at $source_app."
    open "$source_app"
  else
    ditto "$source_app" "$dest"
    open "$dest"
  fi
else
  bun x --bun tauri build --config src-tauri/tauri.release.linux.conf.json --bundles deb
  packages=("$root"/target/release/bundle/deb/xync-svg_*_amd64.deb)
  [[ ${#packages[@]} -eq 1 && -f "${packages[0]}" ]] || { echo "Expected one xync-svg Debian package."; exit 1; }
  sudo apt-get install "${packages[0]}"
  echo "Open xync-svg from the applications menu."
fi
