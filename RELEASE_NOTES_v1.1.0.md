# EzSnip v1.1.0 Release Notes

## What's New
- **Unified 60–30–10 Design System:**
  - Dark mode (`#080808` dominant, `#101010` raised surfaces, `#FAFAFA` secondary), Light mode (`#FAFAFA` dominant, `#FFFFFF` raised surfaces, `#080808` secondary), and `#F97316` default orange accent with automatic readable contrast.
  - Added **Appearance** settings with `System` / `Dark` / `Light` theme modes, 6 accent swatches, editable `#RRGGBB` HEX input, live preview, and **Reset Default**.
- **Configurable Batch Limits & Settings Accessibility:**
  - Configurable active batch limit (`1–30`, default `10`), independent of history retention.
  - Added a custom `22px` vector Settings gear icon (`36×36px` DPI-scaled target) in the Collection header with customizable accent hover state.
  - Made the active batch count pill (e.g. `0/10`) clickable to jump directly to **Settings → Limits**, with hover tooltips.
- **Launch at Windows Startup by Default:**
  - Fresh installations register `EzSnip.exe --minimized` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` to start silently in the system tray, while preserving explicit user preferences (`launch_at_startup=false`) and removing the entry during uninstall.
- **Custom Supersampled Native Icons:**
  - Replaced overlay toolbar and Collection Settings icons with build-time supersampled `AlphaBlend` masks from `assets/custom-icons/`.

## Integrity & SmartScreen Note
`EzSnip-1.1.0-Setup.exe` is currently unsigned. Keep Windows Defender SmartScreen enabled, verify the SHA-256 hash against `SHA256SUMS.txt` using `Get-FileHash .\EzSnip-1.1.0-Setup.exe -Algorithm SHA256`, and click **More info** → **Run anyway** after verifying.
