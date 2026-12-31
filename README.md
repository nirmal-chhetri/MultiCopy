<p align="center">
  <img src="assets/logo.png" width="92" alt="MultiCopy logo" />
</p>

<h1 align="center">MultiCopy</h1>

<p align="center">
  Ultra-lightweight (~0.4 MB idle RAM) pure-Rust Windows 11 clipboard manager, FIFO batch paste queue, saved vault, drag-to-edge shelf, and screen-capture + offline OCR — styled in real optical Liquid Glass.
</p>

<p align="center">
  <a href="https://multicopy.nirmal-chhetri000.workers.dev/download">
    <strong>One-Click Download (Windows 11 Installer)</strong>
  </a>
  &nbsp;·&nbsp;
  <a href="https://multicopy.nirmal-chhetri000.workers.dev">Download Page</a>
  &nbsp;·&nbsp;
  <a href="https://github.com/nirmal-chhetri/MultiCopy/releases/latest">GitHub Releases</a>
</p>

<p align="center">
  <img src="assets/preview.png" width="460" alt="MultiCopy optical Liquid Glass preview" />
</p>

---

## Install (1 Click, No Setup Needed)

1. Go to **[Releases → Latest](https://github.com/nirmal-chhetri/MultiCopy/releases/latest)**.
2. Download **`MultiCopy-Setup.exe`** (recommended — installs to `%LOCALAPPDATA%\MultiCopy`, adds Start Menu shortcut, auto-starts with Windows, and registers in Windows Settings → Apps for clean uninstall).
   - *Prefer zero install?* Download **`MultiCopy.exe`** (portable single executable) and run it anywhere.
3. Run **`MultiCopy-Setup.exe`** — MultiCopy launches immediately in your system tray.

> **Windows SmartScreen note:** Because MultiCopy is an independent open-source app and isn't commercially code-signed yet, Windows may show *"Windows protected your PC"* on first launch. Click **More info → Run anyway** (full source code is right here in this repo).

### Uninstall
- **If installed with `MultiCopy-Setup.exe`:** Open **Windows Settings → Apps → Installed apps → MultiCopy → Uninstall** (or run `%LOCALAPPDATA%\MultiCopy\MultiCopy.exe --uninstall`).
- **If portable:** Right-click the MultiCopy tray icon → **Quit**, then delete `MultiCopy.exe`.

---

## Features

- **Real optical Liquid Glass (`Alt+V`):** 7-pass Direct2D optical glaze over native Windows 11 DWM Acrylic blur (`DWMSBT_TRANSIENTWINDOW`) with satin frost micro-grain, prismatic specular rim, pointer-tracking sheen, and dissolving dividers.
- **Draggable, resizable & always ready:** Drag the top pill bar, resize from any edge/corner (persisted across restarts), toggle **Always on Top** vs **Background Mode**, and close manually via **`×`**, **`Alt+V`**, or **`Esc`**.
- **Focus-preserving click-to-paste:** Click any clip to paste straight into your blinking cursor in another app without stealing focus.
- **Drag-In & Drag-Out:**
  - **Drag anything to the right screen edge** (text, links, files, or lossless full-resolution images) to auto-copy into MultiCopy — hold **`Shift`** to queue.
  - **Drag any clip out of `Alt+V`** directly into Discord, WhatsApp, email, Figma, Photoshop, or File Explorer.
  - **Drag any clip onto a category pill** (`Work`, `Links`, `Code`, `Social`) to categorize it in one gesture.
- **Manual Snippets + dynamic tokens:** Press **`Ctrl+N`** (or right-click a category pill) to save reusable pinned snippets with automatic `{{date}}`, `{{time}}`, and `{{datetime}}` expansion on paste.
- **Quick Peek & OCR Copy:** Press **`Ctrl+Space`** (or middle-click a row) to preview full text, code, files, or full-resolution images alongside 1-click **Copy OCR**.
- **Right-click Transforms & In-Place Edit:** Clean URL tracking parameters (`utm_*`, `fbclid`, `gclid`, `si`, etc.), Single Line, Trim Whitespace, Case changes, Format JSON, and Edit Clip (`Ctrl+Enter` to save).
- **FIFO Batch Paste Queue:** Collect multiple items with `Ctrl+Shift+C`, paste them in exact order with `Ctrl+Shift+V`, or hit **Paste All** to merge/paste sequentially.
- **Screen Capture, Offline OCR & Color Picker (`Alt+Shift+S`):** Multi-monitor snip with copy image (`Enter`), offline Windows OCR text (`T`), save (`S`), or queue (`Q`).
- **Privacy & ultra-low RAM:** Respects Windows clipboard exclusion flags, skips common password managers, stays at **~0.37 MB idle working set / ~2.4 MB private** in the background, and stores everything 100% locally in `%LOCALAPPDATA%\MultiCopy`.

---

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+C` / `Ctrl+V` | Normal copy & paste — silently archived in the background |
| `Alt+V` | Open/close floating Liquid Glass helper (or bring to front in background mode) |
| `Ctrl+Shift+C` | Copy selection directly into the FIFO paste queue |
| `Ctrl+Shift+V` | Pop and paste the next queued item in order |
| `Alt+Shift+S` | Screen snip / offline OCR / color picker |
| `Ctrl+Space` / `Ctrl+P` | Open Quick Peek preview card (also middle-click a row) |
| `Ctrl+N` | Create a new reusable snippet (`{{date}}`, `{{time}}`, `{{datetime}}`) |
| `1–9` / `Shift+Click` | Quick-paste top clips / paste as plain text |
| `Space` / `Ctrl+S` | Toggle queue / save (pin) clip to Vault |

---

## Build from Source

```powershell
# Run all unit tests
cargo test

# Build MultiCopy release binary
cargo build --release

# Build 1-click installer (embeds target/release/multicopy.exe)
cargo build --release --manifest-path installer/Cargo.toml
```

Right-click the stacked-card icon in the system tray to open MultiCopy, snip screen, toggle the right-edge drop zone, pause capture, toggle **Start with Windows**, clear unpinned history, or quit.
