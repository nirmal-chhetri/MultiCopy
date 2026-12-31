<p align="center">
  <img src="assets/logo.png" width="96" alt="MultiCopy logo" />
</p>

<h1 align="center">MultiCopy</h1>

A single-executable, ultra-lightweight, pure-Rust native Windows 11 clipboard manager, FIFO batch paste queue, saved vault, and screen-capture + offline OCR utility.

## Features

- **Zero-friction capture:** Keeps normal `Ctrl+C` / `Ctrl+V` untouched while silently archiving text, rich HTML, full-resolution lossless PNG images, and copied files locally (never wipes older items or images).
- **FIFO batch paste queue:** Collect multiple items in order with `Ctrl+Shift+C`, switch apps once, and paste them sequentially with `Ctrl+Shift+V` — or merge/paste all at once from the palette.
- **Instant Acrylic glass palette (`Alt+V`):** Opens near your cursor with live search across clip text, source apps, and OCR-indexed screenshot text; supports pinned/saved items, `1–9` quick paste, `Shift+Enter` plain-text paste, and 120Hz smooth scrolling.
- **Screen capture & offline OCR (`Alt+Shift+S`):** Multi-monitor region capture with pixel-exact copy (`Enter`), offline Windows OCR text extraction (`T`), save to vault (`S`), or queue (`Q`).
- **Privacy built in:** Respects Windows clipboard exclusion flags (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory`), skips common password managers, and includes a tray **Pause Capture** toggle.

## Hotkeys

| Shortcut | Action |
| --- | --- |
| `Ctrl+C` / `Ctrl+V` | Normal copy/paste — silently archived in the background |
| `Alt+V` | Toggle the floating palette (`Enter` paste, `Shift+Enter` plain text, `1–9` quick paste, `Space` queue, `Ctrl+S` save/pin, `Ctrl+Enter` paste all queued, `Tab` switch tabs, `Delete` remove) |
| `Ctrl+Shift+C` | Copy selection straight into the FIFO queue |
| `Ctrl+Shift+V` | Pop and paste the next item from the FIFO queue in order |
| `Alt+Shift+S` | Open fullscreen snip overlay (`Enter` copy image, `T` copy OCR text, `S` save, `Q` queue, `Esc` / right-click cancel) |

## Architecture

- **Pure Rust + Win32 / WinRT** via the official `windows` crate (no WebView, Electron, or external runtimes).
- **Rendering:** Direct2D + DirectWrite + DWM Acrylic backdrop (`DWMSBT_TRANSIENTWINDOW`, `DWMWCP_ROUND`), per-monitor v2 DPI aware, bounded 24-entry LRU thumbnail cache cleared on hide.
- **Storage:** Bundled SQLite (`rusqlite`, WAL mode, FTS5 full-text search with `LIKE` fallback), SHA-256 deduplication, and atomic PNG + thumbnail storage under `%LOCALAPPDATA%\MultiCopy`.
- **OCR:** Offline `Windows.Media.Ocr` worker thread for both on-demand snips and automatic background indexing of copied images.
- **Release footprint:** ~1.55 MB single stripped `.exe` (`opt-level = "s"`, `lto = "thin"`, `strip = true`, `panic = "abort"`).

## Build & Run

```powershell
# Run unit tests (includes live WinRT OCR test)
cargo test

# Build optimized release binary
cargo build --release

# Launch
.\target\release\multicopy.exe
```

Right-click the stacked-card icon in the system tray to pause capture, enable **Start with Windows**, clear unpinned history, or quit.
