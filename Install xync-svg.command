#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"

mode=${1:-install}
[[ "$mode" == install || "$mode" == --check ]] || { echo "Usage: $0 [--check]"; exit 2; }
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64|Darwin/x86_64)
    platform=macos
    if [[ "$(uname -m)" == arm64 ]]; then
      bun_target=darwin-aarch64
      bun_sha=b5d6bc2e13caf14e57c89661e89efd073ff16165b41bfe43882616410609cd10
      echo "Apple Silicon detected. The app checks Metal and unified memory before tracing."
    elif [[ "$(sysctl -in sysctl.proc_translated 2>/dev/null || true)" == 1 ]]; then
      exec /usr/bin/arch -arm64 /bin/bash "$0" "$@"
    else
      bun_target=darwin-x64
      bun_sha=a4972e778cce4b6a194d7d289f326aa61576d71d80b7a53e9da2f3739566e5fd
      flags=$(sysctl -n machdep.cpu.leaf7_features)
      [[ "$flags" == *AVX2* && "$flags" == *BMI2* ]] || { echo "This Intel Mac needs AVX2 and BMI2 for CPU tracing."; exit 1; }
      echo "Intel Mac detected. Tracing uses the bundled CPU engine."
    fi
    version=$(sw_vers -productVersion)
    major=${version%%.*}
    minor=${version#*.}
    minor=${minor%%.*}
    if (( major < 13 || (major == 13 && minor < 3) )); then
      echo "xync-svg requires macOS 13.3 or later."
      exit 1
    fi
    if ! xcode-select -p >/dev/null 2>&1; then
      [[ "$mode" == --check ]] || xcode-select --install || true
      echo "Finish installing Apple's Command Line Tools, then reopen this installer."
      exit 1
    fi
    export MACOSX_DEPLOYMENT_TARGET=13.3
    [[ "$mode" != --check ]] || exit 0
    ;;
  Linux/x86_64)
    platform=linux
    bun_target=linux-x64
    bun_sha=94559b3b528995a49452f9f2404cec74f2efd7d06e0a000a8cd214b02c3666eb
    if ! command -v apt-get >/dev/null; then
      echo "This installer uses apt on x86-64 Ubuntu or Debian."
      exit 1
    fi
    if command -v nvidia-smi >/dev/null && nvidia-smi --query-gpu=name,compute_cap,memory.free --format=csv,noheader; then
      echo "The app checks CUDA driver compatibility and memory before selecting a GPU."
    else
      echo "NVIDIA acceleration unavailable. Tracing uses the bundled CPU engine."
    fi
    grep -qw avx2 /proc/cpuinfo || { echo "The x64 build tools require an AVX2 CPU."; exit 1; }
    [[ "$mode" != --check ]] || exit 0
    sudo apt-get update
    sudo apt-get install -y build-essential pkg-config git curl unzip cmake perl nasm ca-certificates \
      libwebkit2gtk-4.1-dev libssl-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev patchelf
    ;;
  *)
    echo "Use a supported Mac or an x86-64 Ubuntu or Debian machine."
    exit 1
    ;;
esac

root=$(pwd -P)
tools="$root/.build-tools"
mkdir -p "$tools/bin"
verify_sha() {
  local digest
  if command -v shasum >/dev/null; then digest=$(shasum -a 256 "$1"); else digest=$(sha256sum "$1"); fi
  [[ "${digest%% *}" == "$2" ]] || { echo "Checksum mismatch for $1"; exit 1; }
}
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
  verify_sha "$tools/bun.zip" "$bun_sha"
  unzip -jo "$tools/bun.zip" '*/bun' -d "$tools/bin"
  chmod +x "$tools/bin/bun"
fi

if [[ "$platform" == macos ]] && ! command -v cmake >/dev/null; then
  cmake_archive=cmake-4.1.3-macos-universal
  if [[ ! -x "$tools/$cmake_archive/CMake.app/Contents/bin/cmake" ]]; then
    curl --fail --location --retry 3 "https://github.com/Kitware/CMake/releases/download/v4.1.3/$cmake_archive.tar.gz" --output "$tools/cmake.tar.gz"
    verify_sha "$tools/cmake.tar.gz" c49928ef376f563214902d0a9b5de619febc7d3cef9a42b8ce8e208911d3e50b
    tar -xzf "$tools/cmake.tar.gz" -C "$tools"
  fi
  export PATH="$tools/$cmake_archive/CMake.app/Contents/bin:$PATH"
fi

cd app
bun install --frozen-lockfile
if [[ "$platform" == macos ]]; then
  bun x --bun tauri build --config src-tauri/tauri.release.macos.conf.json --bundles app
  source_app="$root/target/release/bundle/macos/xync-svg.app"
  dest="$HOME/Applications/xync-svg.app"
  mkdir -p "$HOME/Applications"
  if ps -A -o comm= | grep -Fx "$dest/Contents/MacOS/xync-svg" >/dev/null; then
    echo "Quit the running xync-svg app and reopen this installer to finish the upgrade."; exit 1
  fi
  if [[ -L "$dest" || ( -e "$dest" && "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$dest/Contents/Info.plist" 2>/dev/null || true)" != app.xync.svg ) ]]; then
    echo "A different app already occupies $dest. The built app is at $source_app."; exit 1
  fi
  stage=$(mktemp -d "$HOME/Applications/.xync-svg.XXXXXX")
  ditto "$source_app" "$stage/new.app"
  codesign --verify --deep "$stage/new.app"
  "$stage/new.app/Contents/Resources/xync-svg-cli" doctor
  if [[ -d "$dest" ]]; then mv "$dest" "$stage/previous.app"; fi
  if ! mv "$stage/new.app" "$dest"; then
    if [[ -d "$stage/previous.app" ]]; then mv "$stage/previous.app" "$dest"; fi
    exit 1
  fi
  if [[ -d "$stage/previous.app" ]]; then rm -rf "$stage/previous.app"; fi
  rmdir "$stage"
  open "$dest"
else
  bun x --bun tauri build --config src-tauri/tauri.release.linux.conf.json --bundles deb
  version=$(bun -p 'require("./package.json").version')
  package="$root/target/release/bundle/deb/xync-svg_${version}_amd64.deb"
  [[ -f "$package" ]] || { echo "Missing Debian package $package"; exit 1; }
  sudo apt-get install "$package"
  cli=$(dpkg-query -L "$(dpkg-deb -f "$package" Package)" | grep '/xync-svg-cli$')
  "$cli" doctor
  echo "Open xync-svg from the applications menu."
fi
