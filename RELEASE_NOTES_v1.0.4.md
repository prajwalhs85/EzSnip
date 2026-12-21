# EzSnip v1.0.4 Release Notes

## Highlights
- **Official Tabler Icons**: Replaced custom-drawn toolbar and notification icons with official Tabler outline icons (`MIT` license), compiled to native vector polylines at build time with zero runtime dependencies.
- **Cleaner Capture Overlay**: Removed the persistent `N`/`Tab` hint bar beneath the capture toolbar while preserving hover tooltips (`Rectangle (R)`, `Window (W)`, `Fullscreen (F)`, `New Batch (N)`, `Save PNG (S)`, `Cancel (Esc)`).
- **Shortcut Reference & Notices**: Added a compact overlay shortcut reference in **Settings** and **About EzSnip...**, plus `THIRD_PARTY_NOTICES.txt` in portable and installer distributions.
- **Configurable Batch Limit (from v1.0.3)**: Default 15-item active batch limit (configurable `5–30` in Settings), capacity guard that never deletes captures or overwrites the clipboard, and independent history retention.

## Artifacts & Verification
- **Portable:** `EzSnip-v1.0.4-win64-portable.zip` (includes `EzSnip.exe`, `README.md`, `LICENSE`, `PRIVACY.md`, `THIRD_PARTY_NOTICES.txt`)
- **Installer:** `EzSnip-1.0.4-Setup.exe` (user-level install with Start Menu shortcut & history-preserving uninstaller)
- **Checksums:** Verify against `SHA256SUMS.txt`.
