# EzSnip

Lightweight, native Windows 11 x64 screenshot and batch-composition utility built in Rust + Win32.

## Features
- **Two-Shortcut Workflow**:
  - `Win+Shift+A` (default enabled): Capture and append to the active **Batch**, asynchronously compose a combined image (`Smart Grid`, `Vertical`, or `Horizontal`), and copy it to the clipboard.
  - `Win+Shift+S` (default Windows Snipping Tool): Optional EzSnip replacement in Settings for individual captures saved to **History** without entering the batch.
- **Multi-Monitor & Per-Monitor DPI Aware**: Captures across negative virtual screen coordinates before displaying the overlay so UI chrome never contaminates screenshots.
- **Modern Native UI**: Compact glass-style icon-only capture toolbar (with opaque fallback when Windows transparency is disabled), hover tooltips, non-focus-stealing bottom-right toast notifications, and dark/light DWM-themed Collection & Settings windows.
- **Lossless Local Storage & Batch Isolation**: Persists History (`sessions/active/`) and Active Batch (`batches/active/`) separately across restarts; `New Batch` archives originals without deleting them.
- **Offline Readability & Quality Profiles**: Uses `fast_image_resize` and local `Windows.Media.Ocr` with configurable quality profiles (`Balanced`, `AI Readability`, `Original`, `Compact`) and PNG size limits.

## Keyboard Shortcuts

| Shortcut | Context | Action |
|---|---|---|
| `Win+Shift+A` | Global | Start Batch Capture (append or new batch) |
| `Win+Shift+S` | Global | Windows Snipping Tool (or EzSnip History Capture if enabled) |
| `R` / `1` | Overlay | Rectangle region selection |
| `W` / `2` | Overlay | Window selection |
| `F` / `3` | Overlay | Fullscreen monitor selection |
| `Tab` | Overlay | Toggle Rectangle / Window mode |
| `N` | Overlay (Batch) | Toggle Append vs. New Batch |
| `S` | Overlay | Toggle Save PNG after capture |
| `Esc` / Right-Click | Overlay | Cancel without modifying batch or clipboard |

## Installation
- **Windows Installer (`EzSnip-1.0.4-Setup.exe`)**: Installs to `%LOCALAPPDATA%\Programs\EzSnip`, creates a Start Menu shortcut, and registers an Add/Remove Programs uninstaller (with an option to preserve screenshot history on uninstall). No administrator elevation required.
- **Portable (`EzSnip-v1.0.4-win64-portable.zip`)**: Extract and run `EzSnip.exe` directly from any folder.

## Configuration
Open **Settings...** from the system tray context menu to configure:
- `Win+Shift+A` and `Win+Shift+S` interception
- Quality Profile (`Balanced`, `AI Readability`, `Original`, `Compact`) & Max Combined PNG Size (`5–128 MB`)
- Notification Auto-Dismiss (`1.0–10.0 s`)
- History Retention Limit (`Unlimited` or `25–200` items; independent of batch limit)
- Active Batch Limit (`5–30` items, default `15`)
- Launch silently in system tray at Windows startup (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)

Settings are stored locally in `%LOCALAPPDATA%\EzSnip\settings.ini` and `%LOCALAPPDATA%\EzSnip\composition.ini`.

## Privacy
EzSnip runs 100% locally with zero network requests, no telemetry, and no keystroke logging. See [PRIVACY.md](PRIVACY.md) for full details.

## Building from Source
Requirements:
- Windows 11 x64
- Rust toolchain (`1.85+` / MSVC)
- Windows 10/11 SDK (`rc.exe` for embedding application icon and version metadata)

```powershell
cargo test
cargo build --release
```

The compiled executable is output to `target\release\EzSnip.exe`.

## License
MIT License — see [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).
