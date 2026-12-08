# xync-svg

xync-svg converts images to editable SVG on your computer. Preview the drawing as it traces, inspect the SVG source, or convert an entire folder using Exact, Drawing, or Photo presets.

## Install

| System | Installation |
| --- | --- |
| Windows 10 or 11, x64, supported NVIDIA GPU | Open the xync-svg setup EXE. It installs for your Windows account and creates a Start menu entry. |
| Apple Silicon Mac, macOS 13.3 or later | Extract the Mac/Linux source installer into a writable folder. Open **Install xync-svg.command**. It builds the app on your Mac and installs it in your Applications folder. This includes M1 through M5 machines and Apple Silicon iMacs. |
| Ubuntu or Debian x86-64, supported NVIDIA GPU | Extract the same installer. Run `bash "Install on Linux.sh"` in the extracted folder. The script installs build dependencies with apt, builds a .deb locally and installs it. |

The Mac and Linux installers compile the desktop app on first installation. Allow internet access for the toolchain and dependencies, and several GB of temporary space for the build. macOS requires Apple’s Command Line Tools. Linux requires WebKitGTK 4.1 development packages and an NVIDIA driver compatible with the selected engine. The Metal engine targets Apple Silicon. Intel iMacs, AMD Linux GPUs, and CPU-only systems are outside these builds.

## First trace

1. Open **Engine**, choose an engine folder, then select **Download and use**. Windows and Linux check the driver and GPU compute capability to select a CUDA runtime and a build for the GPU family. Apple Silicon uses Metal.
2. Open **Models**, choose a model folder, and select **Download for this GPU**. The app estimates available memory and downloads a Q8 or Q4 decoder plus the vision encoder. The model download supports resuming and checks SHA-256 against the pinned catalog. Plan for about 4 GB for the Q8 model files.
3. On **Trace**, choose an image or folder, select the output location, and click **Trace**. Generation runs offline. For another installation, you may reuse a compatible local engine directory and the same model files.

## Build and update

From the repository on Windows, run **Build on Windows.ps1** using PowerShell. It uses the project’s local build toolchain on this PC. Elsewhere it requires Rust 1.99 or later, Bun, MSVC with the Windows SDK, CMake and Ninja. The NSIS installer is written to `target/release/bundle/nsis`. The two native executables are `xync-svg` and `xync-svg-cli`.

On Linux the local installer leaves a reusable .deb in `target/release/bundle/deb`. On macOS it leaves a reusable application in `target/release/bundle/macos`. The local source installer downloads build tools into its own `.build-tools` directory. Future application updates use a new xync-svg package. Engine and model downloads are available within the app.

## Project

[xync-svg on GitHub](https://github.com/dexterR35/xync-svg). Licensing and third-party acknowledgments are in LICENSE and NOTICE.
