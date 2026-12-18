# xync-svg

[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-7c3aed)](LICENSE)
[![Platforms: Windows, macOS, Linux](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-334155)](#availability)
![Processing: Local](https://img.shields.io/badge/processing-local-0f766e)

xync-svg is a desktop app that converts images into SVG files on your computer. Turn a PNG, JPEG, or WebP into artwork you can resize and refine in a vector editor. The app shows the original image, the drawing preview, and the SVG side by side.

## Preview

![xync-svg in Photo mode, showing the original portrait, converted artwork, and SVG source side by side](docs/media/xync-svg-photo-preview.png)

[Watch the xync-svg demo (20 seconds, MP4)](docs/media/xync-svg-demo.mp4)

## What you can use it for

- Turn a logo or icon into reusable artwork for a website, presentation, or design file.
- Rebuild a diagram, chart, or sketch from a flat image so you can refine its shapes.
- Convert a folder of assets in one batch.
- Preserve glow, texture, and soft transparency when those details matter to the design.

## How it works

Choose an image or folder, pick a preset, and start the conversion. The SVG is saved beside the source image by default. You can also choose a separate output folder.

| Preset | When to use it |
| --- | --- |
| **Exact** | Logos, icons, diagrams, and other artwork with defined shapes and edges. |
| **Drawing** | Illustrations and sketches. |
| **Photo** | Natural scenes and photos you want to turn into vector artwork. |
| **Realistic** | Images with glow, texture, or soft transparency. The SVG combines editable flat-color shapes with a lossless image layer that preserves fine details. |

**Realistic** runs on the CPU without a model download. **Exact**, **Drawing**, and **Photo** use Baidu’s Unlimited-SVG model. Download the recommended model from the **Models** page once, then convert images offline. Compatible NVIDIA GPUs on Windows and Linux and Apple Silicon Macs can accelerate model-based conversion. A CPU engine is bundled.

## Availability

xync-svg supports Windows 10 and 11 (x64), macOS 13.3 or later, and x86-64 Ubuntu and Debian. GitHub [Releases](https://github.com/dexterR35/xync-svg/releases) currently has no published installer. The repository includes [Windows build](Build%20on%20Windows.ps1), [macOS install](Install%20xync-svg.command), and [Linux install](Install%20on%20Linux.sh) scripts.

## Credits and license

xync-svg is based on [Limn](https://github.com/NairoDorian/Limn_Image_to_SVG) and uses [Baidu’s Unlimited-SVG](https://github.com/baidu/Unlimited-SVG) for model-based conversion. The application is licensed under [Apache 2.0](LICENSE). See [NOTICE](NOTICE) for third-party credits and license terms.
