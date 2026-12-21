# EzSnip Privacy Policy

EzSnip is a 100% local, offline Windows 11 screenshot and batch composition utility.

## Zero Network Activity
- EzSnip makes **no network requests**, has no telemetry, no analytics, and no cloud services.

## Local Screenshot Storage
- Individual history captures are stored as lossless PNGs under `%LOCALAPPDATA%\EzSnip\sessions\active\`.
- Batch captures and archived batches are stored under `%LOCALAPPDATA%\EzSnip\batches\`.
- Captures remain strictly on your local disk until you delete them, clear the session, configure history retention limits, or uninstall without preserving history.

## Offline OCR
- When batch composition analyzes text readability, EzSnip uses the local Windows Runtime `Windows.Media.Ocr` API entirely offline on your device. No images or recognized text leave your machine.

## Clipboard Behavior
- Completed captures and composed batch images are written to the local Windows clipboard (`CF_DIB`) only on explicit capture completion, undo regeneration, or manual copy actions. Cancelled or failed captures never overwrite the clipboard.

## Keyboard Handling & Diagnostic Logging
- The `WH_KEYBOARD_LL` hook inspects only `Win`, `Shift`, `A`, and (when enabled) `S`. Unrelated keystrokes are passed through immediately and are **never** recorded or logged.
- Bounded diagnostic logs (`%LOCALAPPDATA%\EzSnip\ezsnip.log`, 512 KB cap) record only lifecycle and error metadata—never screenshot contents, UI labels, or unrelated input.
