# XISF Viewer

A small, fast desktop viewer for astrophotography frames: **XISF** (PixInsight) and **FITS**.

Decoding, debayering and the STF-style auto-stretch come from
[rustafits](https://github.com/eg013ra1n/rustafits) by Vilen Sharifov
(library name `astroimage`). This app adds the window around it.

## Features

- Opens `.xisf` (uncompressed, zlib, LZ4, Zstd) and `.fits` / `.fit` / `.fts` / `.fz` / `.fits.gz`
- Mono, RGB and OSC (Bayer) frames; 8/16/32-bit integer and float samples
- Automatic screen stretch, so linear frames are visible immediately
- Zoom around the cursor, pan, fit / 100%
- FITS keywords panel
- Step through all images in the same folder, keeping zoom and position, so you can compare
  the same spot across frames (the view resets to fit only when the next image has a different size)
- Open via button, drag & drop, or command line (`xisf-viewer.exe image.xisf`, so it works with Windows "Open with")

## Controls

| Action | Input |
| --- | --- |
| Open file | `O` or **Open…** button, or drop a file on the window |
| Previous / next file in folder | `←` / `→` (or `PgUp` / `PgDn`) |
| Zoom | mouse wheel / touchpad pinch |
| Pan | drag with left mouse button |
| Fit to window | `F`, `0`, or double-click |
| 100% (1 screen pixel = 1 image pixel) | `1` |
| Show / hide FITS header | `H` |

The status bar shows the image size, sample type, mono/color/OSC pattern, file size and decode time.
The top-right corner shows zoom and the image pixel under the cursor.

## Download

Every push to `main` builds a Windows `.exe` with GitHub Actions. Open the
**Actions** tab, pick the latest run and download the `xisf-viewer-windows` artifact.
Pushing a tag like `v0.1.0` also attaches the `.exe` to a GitHub Release.

## Building

```powershell
cargo build --release
# -> target\release\xisf-viewer.exe
```

With the default MSVC Rust toolchain you need the Visual Studio C++ Build Tools.

To skip Visual Studio, use the GNU toolchain (`rustup default stable-x86_64-pc-windows-gnu`).
On that toolchain, recent `windows-*` crates need `dlltool.exe` *and* the GNU
assembler `as.exe` on `PATH`. The toolchain ships `dlltool` but not `as`. The
[MSYS2](https://packages.msys2.org/) `mingw-w64-ucrt-x86_64-binutils` package
(plus its zlib/zstd/libintl/libiconv/libwinpthread DLLs) supplies both.

Large images (larger than the GPU's maximum texture size, usually 16384 px) are
shown downscaled; the status bar and pixel coordinates still refer to the full-size image.
