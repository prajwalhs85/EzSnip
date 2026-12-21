<div align="center">
  <img src="docs/assets/ezsnip-logo.svg" alt="EzSnip Logo" width="96" height="96" />
  <h1>EzSnip</h1>
  <p><strong>Lightweight Windows 11 screenshot utility that combines multiple captures into AI-readable images.</strong></p>

  <p>
    <a href="https://github.com/prajwalhs85/EzSnip/releases/tag/v1.0.4"><img src="https://img.shields.io/badge/Version-v1.0.4-38BDF8?style=for-the-badge" alt="Version v1.0.4" /></a>
    <img src="https://img.shields.io/badge/Windows-11%20x64-0078D4?style=for-the-badge" alt="Windows 11 x64" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-22C55E?style=for-the-badge" alt="MIT License" /></a>
  </p>

  <p>
    <a href="https://github.com/prajwalhs85/EzSnip/releases/download/v1.0.4/EzSnip-1.0.4-Setup.exe"><img src="https://img.shields.io/badge/Download-Windows%20Installer%20(.exe)-0078D4?style=for-the-badge" alt="Download Windows Installer" /></a>
    <a href="https://github.com/prajwalhs85/EzSnip/releases/download/v1.0.4/EzSnip-v1.0.4-win64-portable.zip"><img src="https://img.shields.io/badge/Download-Portable%20ZIP-1E293B?style=for-the-badge" alt="Download Portable ZIP" /></a>
    <a href="https://github.com/prajwalhs85/EzSnip/releases/download/v1.0.4/SHA256SUMS.txt"><img src="https://img.shields.io/badge/Verify-SHA256SUMS.txt-334155?style=for-the-badge" alt="SHA256 Checksums" /></a>
  </p>

  <p>
    <a href="https://prajwalhs85.github.io/EzSnip/">Project Website</a> &bull;
    <a href="https://github.com/prajwalhs85/EzSnip/releases/tag/v1.0.4">Release Notes</a> &bull;
    <a href="PRIVACY.md">Privacy Policy</a>
  </p>
</div>

> [!NOTE]
> **Windows SmartScreen Notice (Unsigned Installer):** `EzSnip-1.0.4-Setup.exe` is currently unsigned, so Windows Defender SmartScreen may display an "Unknown publisher" prompt. Do **not** disable SmartScreen—verify the download against [SHA256SUMS.txt](https://github.com/prajwalhs85/EzSnip/releases/download/v1.0.4/SHA256SUMS.txt) first:
>
> ```powershell
> Get-FileHash .\EzSnip-1.0.4-Setup.exe -Algorithm SHA256
> ```
>
> Once the hash matches, click **More info** &rarr; **Run anyway** in the SmartScreen prompt.

---

## How It Works

<div align="center">
  <img src="docs/assets/workflow.svg" alt="Capture, Combine, Share workflow illustration" width="100%" />
</div>

<br />

<div align="center">
  <img src="docs/assets/ui-preview.svg" alt="Illustration of EzSnip capture toolbar and notification" width="100%" />
  <br />
  <sub><em>Illustration: EzSnip glass capture toolbar, hover tooltip, and non-focus-stealing batch notification.</em></sub>
</div>

## Key Features
- **Two-Shortcut Workflow**:
  - `Win+Shift+A` (default enabled): Capture and append to the active **Batch**, asynchronously compose a combined image, and copy it straight to the clipboard.
  - `Win+Shift+S` (default Windows Snipping Tool): Optionally replace with EzSnip in **Settings** for individual captures saved only to **History**.
- **Smart Composition**: Arranges captures in chronological order using **Smart Grid**, **Vertical**, or **Horizontal** layouts with `fast_image_resize` (`Lanczos3`) and offline `Windows.Media.Ocr` readability checks.
- **Multi-Monitor & Per-Monitor DPI Aware**: Captures the virtual desktop (including negative coordinates) *before* rendering the overlay so UI chrome never contaminates screenshots.
- **Safe Batch & History Persistence**: Separates History (`sessions/active/`) from Active Batch (`batches/active/`); **New Batch** (`N`) archives originals without deleting them, and a configurable batch limit (default `15`, `5–30`) prevents overflow without overwriting the clipboard.
- **Zero-Bloat Native Win32**: Built in Rust with native Win32/DWM styling, dark/light theme support, opaque fallback when Windows transparency is disabled, and official [Tabler Icons](https://github.com/tabler/tabler-icons) (MIT) embedded at build time.

## Keyboard Shortcuts

| Shortcut | Context | Action |
|---|---|---|
| `Win+Shift+A` | Global | Batch Capture (append or new batch) |
| `Win+Shift+S` | Global | Windows Snipping Tool (or EzSnip History Capture if enabled) |
| `R` / `1` | Overlay | Rectangle region selection |
| `W` / `2` | Overlay | Window selection |
| `F` / `3` | Overlay | Fullscreen monitor selection |
| `Tab` | Overlay | Toggle Rectangle / Window mode |
| `N` | Overlay (Batch) | Toggle Append vs. New Batch |
| `S` | Overlay | Toggle Save PNG after capture |
| `Esc` / Right-Click | Overlay | Cancel without modifying batch or clipboard |

## Installation & Configuration
- **Installer (`EzSnip-1.0.4-Setup.exe`)**: User-level install to `%LOCALAPPDATA%\Programs\EzSnip` (no admin required) with Start Menu shortcut and history-preserving uninstaller.
- **Portable (`EzSnip-v1.0.4-win64-portable.zip`)**: Extract and run `EzSnip.exe` directly.
- **Settings**: Right-click the system tray icon and choose **Settings...** to configure shortcuts, quality profile (`Balanced`, `AI Readability`, `Original`, `Compact`), max PNG size (`5–128 MB`), toast duration, history retention, batch limit (`5–30`), and silent Windows startup.

## Privacy
EzSnip runs **100% offline** with zero telemetry, zero network requests, and no keystroke logging. See [PRIVACY.md](PRIVACY.md).

## Building from Source
Requires Windows 11 x64, Rust (`1.85+` MSVC), and the Windows 10/11 SDK (`rc.exe`):

```powershell
cargo test
cargo build --release
```

Output binary: `target\release\EzSnip.exe`.

## License
MIT License — see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).
