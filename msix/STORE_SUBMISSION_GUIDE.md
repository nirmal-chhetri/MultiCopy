# Publishing MultiCopy to the Microsoft Store (\$0 / Lifetime Free)

Microsoft eliminated developer registration fees for individual developers — there is **no signup fee**, **no credit card required**, and **no annual renewal**. Once approved, Microsoft signs MultiCopy for you so users get a **true 1-click "Get" install**, **automatic updates**, and **zero Windows SmartScreen warnings**.

---

## Step 1: Create Your Free Individual Developer Account (3 minutes)

1. Go to **[https://storedeveloper.microsoft.com](https://storedeveloper.microsoft.com)**.
2. Choose **Individual developer (free)**.
3. Sign in with your personal Microsoft account and complete the government photo ID + selfie check.
4. You'll land directly in **Microsoft Partner Center** with zero payment prompts.

---

## Step 2: Reserve the Name & Copy Your 3 Identity Values

1. In Partner Center → **Apps and games** → **New product** → **MSIX or PWA app**.
2. Reserve the name **`MultiCopy`** (or a variant like `MultiCopy Clipboard` if taken).
3. Go to **Product management → Product identity** and copy these 3 exact values:
   - `Package/Identity/Name`
   - `Package/Identity/Publisher` (starts with `CN=...`)
   - `Package/Properties/PublisherDisplayName`

---

## Step 3: Build Your Store-Ready `MultiCopy.msix` (10 seconds)

Run this one command from `d:\PP\muticopy` with the 3 values you copied:

```powershell
.\msix\build_msix.ps1 `
  -IdentityName "YOUR_IDENTITY_NAME" `
  -Publisher "CN=YOUR_PUBLISHER_GUID" `
  -PublisherDisplayName "YOUR_DISPLAY_NAME"
```

This creates **`d:\PP\muticopy\dist\MultiCopy.msix`** with all scaled icons, unplated taskbar icons, `resources.pri`, and the Store-compliant manifest.

> **Do NOT sign this file yourself.** Microsoft Partner Center automatically signs the `.msix` with Microsoft's trusted certificate after certification.

---

## Step 4: Upload & Submit (Copy-Paste Ready)

In Partner Center, start your submission:

1. **Packages:** Upload **`d:\PP\muticopy\dist\MultiCopy.msix`**.
2. **Properties:**
   - **Category:** `Productivity`
   - **Privacy Policy URL:** `https://multicopy.nirmal-chhetri000.workers.dev/privacy`
3. **Age ratings:** Complete the short IARC questionnaire (select "No" to violence/mature/user-sharing — results in **Everyone / 3+**).
4. **Store listings (English):**
   - **App icon (300×300):** upload `msix\store_listing\StoreIcon_300x300.png`
   - **Screenshot (1920×1080):** upload `msix\store_listing\Screenshot_1920x1080.png`
   - **Short description:**
     > Ultra-lightweight (~0.4 MB idle RAM) Liquid Glass clipboard manager, batch paste queue, drag-to-edge shelf, and offline OCR for Windows 11.
   - **Description (paste verbatim):**
     > MultiCopy makes copy-paste effortless on Windows 11 while using less than 1 MB of idle RAM. Built in pure Rust with native Win32, Direct2D, DWM Acrylic optical Liquid Glass, SQLite FTS5 search, and offline Windows OCR — with zero cloud, zero accounts, and zero telemetry.
     >
     > • Floating Liquid Glass Helper (Alt+V): Draggable, resizable, Always-on-Top / Background toggle, manual close, and focus-preserving click-to-paste straight into your active cursor.
     > • Drag-In & Drag-Out: Drag text, links, files, or lossless full-resolution images to the right edge of your screen to auto-copy (hold Shift to queue). Drag any clip out of MultiCopy directly into Discord, WhatsApp, email, or editors.
     > • Categories & Reusable Snippets: Drag clips onto category pills (Work, Links, Code, Social) or press Ctrl+N to save pinned snippets with automatic {{date}}, {{time}}, and {{datetime}} tokens.
     > • Quick Peek & 1-Click OCR (Ctrl+Space): Inspect full text, code, files, or crisp images in a side glass card and copy extracted OCR text in one click.
     > • Smart Right-Click Transforms & In-Place Editor: Strip URL tracking parameters, collapse to single line, trim whitespace, change case, format JSON, or edit clips directly.
     > • FIFO Batch Paste Queue: Collect multiple items with Ctrl+Shift+C and paste them sequentially with Ctrl+Shift+V.
     > • Screen Capture & Offline OCR (Alt+Shift+S): Snip any screen region, extract text offline, save to Vault, or pick hex colors.
     > • 100% Local & Private: Respects Windows clipboard exclusion flags and skips common password managers. All data stays strictly in %LOCALAPPDATA%\MultiCopy.
5. **Submission options → Notes for certification:**
   > MultiCopy is a desktop clipboard manager and screen OCR utility packaged with `runFullTrust`. It requires full trust to register global hotkeys (`Alt+V`, `Ctrl+Shift+C`, `Ctrl+Shift+V`, `Alt+Shift+S`), listen for clipboard updates via `AddClipboardFormatListener`, provide an optional right-edge drag-and-drop shelf (`IDropTarget`), and paste into the user's active window (`SendInput`). No user data leaves the device.
6. Click **Submit to the Store**. Certification typically takes **1–3 business days**.

---

## Step 5: Link Your Download Page to the Store

Once approved, copy your `apps.microsoft.com` Store link and share it — we can also point **`https://multicopy.nirmal-chhetri000.workers.dev`** straight to your Microsoft Store button so every visitor gets a **zero-SmartScreen, 1-click install**!
