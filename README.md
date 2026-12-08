# xync-svg

xync-svg converts images to editable SVG on your computer. Preview the drawing as it traces, inspect the SVG source, or convert an entire folder using Exact, Drawing, or Photo presets.

## Install

| System | Installation |
| --- | --- |
| Windows 10 or 11, x64 | Run the per-user setup EXE. The installer checks the tracing device and engine. |
| macOS 13.3 or later | Extract the source archive into a writable folder and open **Install xync-svg.command**. It builds and installs the app in your Applications folder. |
| Ubuntu or Debian, x86-64 | Extract the same archive and run `bash "Install on Linux.sh"`. It builds and installs a .deb. |

Windows and Linux use CUDA on compatible NVIDIA cards with a driver supporting CUDA 12 or later. The download includes the CUDA runtime. The CUDA toolkit is optional. On a multi-GPU computer the app picks the eligible visible card with the most free memory and runs the engine on that card.

Apple Silicon Macs (M1 through M5, including iMacs) use Metal when available. The CPU engine is included on every platform and works without a GPU download. It also handles Intel Macs and Windows or Linux PCs with AMD or integrated graphics. The x64 CPU engine requires AVX2, BMI2, FMA and F16C. The app checks available memory for the chosen model before tracing. CPU tracing can take several minutes per image.

Mac and Linux installation requires internet access and several GB of temporary space for the toolchain and build. macOS requires Apple’s Command Line Tools. Linux requires WebKitGTK 4.1 development packages. To check build prerequisites before installing, run `bash "Install xync-svg.command" --check` in the extracted folder.

## First trace

1. Open **Engine** to see the selected device. For hardware acceleration, choose an engine folder and select **Download and use**. The CPU engine works while GPU setup is pending.
2. Open **Models**, choose a folder and select **Download recommended model**. The app downloads a Q8 or Q4 decoder plus the vision encoder. Allow about 4 GB for the Q8 model files. Downloads resume and are checked against SHA-256.
3. On **Trace**, choose an image or folder, select the output location and click **Trace**. Generation runs offline. Compatible engine and model files can be reused after an upgrade.

Run `xync-svg-cli doctor` for an offline device, memory, engine and model check. Set `XYNC_SVG_BACKEND=cpu` for one launch to choose the bundled CPU engine explicitly. CUDA device visibility can be restricted with `CUDA_VISIBLE_DEVICES`.

## Build and update

From the repository on Windows, run **Build on Windows.ps1** using PowerShell. It uses the projectâ€™s local build toolchain on this PC. Elsewhere it requires Rust 1.99 or later, Bun, MSVC with the Windows SDK, CMake and Ninja. The NSIS installer is written to `target/release/bundle/nsis`. The two native executables are `xync-svg` and `xync-svg-cli`.

On Linux the local installer leaves a reusable .deb in `target/release/bundle/deb`. On macOS it leaves a reusable application in `target/release/bundle/macos`. The local source installer downloads build tools into its own `.build-tools` directory. Future application updates use a new xync-svg package. Engine and model downloads are available within the app.

## Project

[xync-svg on GitHub](https://github.com/dexterR35/xync-svg). Licensing and third-party acknowledgments are in LICENSE and NOTICE.
