const RELEASE_BASE =
  "https://github.com/nirmal-chhetri/MultiCopy/releases/latest/download";
const ASSET_BASE =
  "https://raw.githubusercontent.com/nirmal-chhetri/MultiCopy/main/assets";

const LANDING_HTML = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>MultiCopy — Download for Windows 11</title>
  <meta name="description" content="Ultra-lightweight (~0.4 MB idle RAM) pure-Rust Windows 11 clipboard manager, batch paste queue, drag-to-edge shelf, and offline OCR in real Liquid Glass." />
  <link rel="icon" type="image/png" href="/logo.png" />
  <meta property="og:title" content="MultiCopy — Liquid Glass Clipboard Manager for Windows 11" />
  <meta property="og:description" content="0.38 MB idle RAM. Drag to right edge to copy. Drag clips out to any app. Screen OCR & batch paste queue. 1-click free install." />
  <meta property="og:image" content="/preview.png" />
  <style>
    :root {
      color-scheme: dark;
      --bg: #080a0f;
      --text: rgba(248, 249, 252, 0.96);
      --text-dim: rgba(210, 216, 226, 0.78);
      --text-muted: rgba(154, 163, 180, 0.72);
      --accent: #3b82f6;
      --accent-bright: #93c5fd;
    }

    * {
      box-sizing: border-box;
      margin: 0;
      padding: 0;
    }

    body {
      min-height: 100vh;
      font-family: "Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, sans-serif;
      color: var(--text);
      background:
        radial-gradient(640px 420px at 18% 8%, rgba(59, 130, 246, 0.20), transparent 62%),
        radial-gradient(560px 400px at 84% 88%, rgba(96, 165, 250, 0.14), transparent 64%),
        radial-gradient(480px 320px at 78% 18%, rgba(255, 255, 255, 0.06), transparent 68%),
        var(--bg);
      display: flex;
      justify-content: center;
      padding: 44px 20px 64px;
      -webkit-font-smoothing: antialiased;
    }

    .wrap {
      width: 100%;
      max-width: 920px;
      display: flex;
      flex-direction: column;
      gap: 28px;
    }

    .glass {
      position: relative;
      border-radius: 22px;
      background: linear-gradient(135deg, rgba(255, 255, 255, 0.11) 0%, rgba(255, 255, 255, 0.03) 38%, rgba(160, 200, 255, 0.05) 100%);
      backdrop-filter: blur(28px) saturate(160%);
      -webkit-backdrop-filter: blur(28px) saturate(160%);
      box-shadow:
        0 24px 60px rgba(0, 0, 0, 0.48),
        inset 0 1px 0 rgba(255, 255, 255, 0.36),
        inset 0 -1px 2px rgba(0, 0, 0, 0.28);
      overflow: hidden;
    }

    .glass::before {
      content: "";
      position: absolute;
      inset: 0;
      border-radius: inherit;
      padding: 1px;
      background: linear-gradient(
        135deg,
        rgba(255, 255, 255, 0.56) 0%,
        rgba(255, 255, 255, 0.09) 34%,
        rgba(255, 255, 255, 0.06) 58%,
        rgba(180, 218, 255, 0.28) 100%
      );
      -webkit-mask: linear-gradient(#fff 0 0) content-box, linear-gradient(#fff 0 0);
      -webkit-mask-composite: xor;
      mask-composite: exclude;
      pointer-events: none;
    }

    .hero {
      padding: 40px;
      display: grid;
      grid-template-columns: 1.05fr 0.95fr;
      gap: 36px;
      align-items: center;
    }

    .brand {
      display: flex;
      align-items: center;
      gap: 14px;
      margin-bottom: 18px;
    }

    .logo {
      width: 54px;
      height: 54px;
      border-radius: 14px;
      box-shadow: 0 10px 24px rgba(0, 0, 0, 0.45);
      border: 1px solid rgba(255, 255, 255, 0.18);
    }

    .brand-name {
      font-size: 28px;
      font-weight: 650;
      letter-spacing: -0.025em;
    }

    .brand-tag {
      font-size: 12px;
      color: var(--text-muted);
      margin-top: 2px;
    }

    h1 {
      font-size: clamp(28px, 3.6vw, 40px);
      line-height: 1.12;
      letter-spacing: -0.03em;
      font-weight: 650;
      margin-bottom: 14px;
    }

    .lead {
      color: var(--text-dim);
      font-size: 15.5px;
      line-height: 1.55;
      margin-bottom: 22px;
    }

    .pills {
      display: flex;
      flex-wrap: wrap;
      gap: 8px;
      margin-bottom: 26px;
    }

    .pill {
      padding: 5px 11px;
      border-radius: 999px;
      font-size: 12px;
      font-weight: 550;
      color: var(--text-dim);
      background: rgba(255, 255, 255, 0.06);
      border: 1px solid rgba(255, 255, 255, 0.11);
    }

    .cta-row {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 14px;
    }

    .btn-primary {
      display: inline-flex;
      align-items: center;
      gap: 10px;
      padding: 13px 22px;
      border-radius: 12px;
      text-decoration: none;
      font-size: 15px;
      font-weight: 600;
      color: #fff;
      background: linear-gradient(135deg, rgba(78, 146, 252, 0.96), rgba(37, 99, 235, 0.94));
      border: 1px solid rgba(255, 255, 255, 0.28);
      box-shadow:
        0 10px 26px rgba(37, 99, 235, 0.36),
        inset 0 1px 0 rgba(255, 255, 255, 0.36);
      transition: transform 0.16s ease, filter 0.16s ease;
    }

    .btn-primary:hover {
      transform: translateY(-1px);
      filter: brightness(1.08);
    }

    .btn-primary:active {
      transform: translateY(0);
    }

    .btn-secondary {
      color: var(--text-dim);
      text-decoration: none;
      font-size: 13.5px;
      font-weight: 500;
      border-bottom: 1px solid rgba(255, 255, 255, 0.22);
      padding-bottom: 2px;
      transition: color 0.15s ease, border-color 0.15s ease;
    }

    .btn-secondary:hover {
      color: var(--text);
      border-color: rgba(255, 255, 255, 0.55);
    }

    .note {
      margin-top: 14px;
      font-size: 12px;
      color: var(--text-muted);
      line-height: 1.5;
    }

    .preview-frame {
      border-radius: 16px;
      overflow: hidden;
      border: 1px solid rgba(255, 255, 255, 0.14);
      box-shadow: 0 18px 44px rgba(0, 0, 0, 0.52);
      background: rgba(12, 15, 22, 0.6);
    }

    .preview-frame img {
      display: block;
      width: 100%;
      height: auto;
    }

    .grid {
      display: grid;
      grid-template-columns: repeat(3, 1fr);
      gap: 14px;
    }

    .card {
      padding: 20px;
      border-radius: 16px;
    }

    .card h3 {
      font-size: 14.5px;
      font-weight: 600;
      margin-bottom: 6px;
      color: var(--text);
    }

    .card p {
      font-size: 13px;
      line-height: 1.5;
      color: var(--text-muted);
    }

    .kbd {
      display: inline-block;
      padding: 1px 6px;
      font-size: 11.5px;
      font-family: "Cascadia Mono", ui-monospace, monospace;
      color: var(--accent-bright);
      background: rgba(59, 130, 246, 0.14);
      border: 1px solid rgba(147, 197, 253, 0.24);
      border-radius: 5px;
    }

    .steps {
      padding: 22px 26px;
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: center;
      gap: 16px;
      font-size: 13px;
      color: var(--text-dim);
    }

    .steps strong {
      color: var(--text);
    }

    footer {
      text-align: center;
      font-size: 12px;
      color: var(--text-muted);
    }

    footer a {
      color: var(--text-dim);
      text-decoration: none;
    }

    footer a:hover {
      text-decoration: underline;
    }

    @media (max-width: 780px) {
      .hero {
        grid-template-columns: 1fr;
        padding: 28px 22px;
      }
      .grid {
        grid-template-columns: 1fr;
      }
      .steps {
        flex-direction: column;
        align-items: flex-start;
      }
    }
  </style>
</head>
<body>
  <main class="wrap">
    <section class="glass hero">
      <div>
        <div class="brand">
          <img class="logo" src="/logo.png" alt="MultiCopy icon" />
          <div>
            <div class="brand-name">MultiCopy</div>
            <div class="brand-tag">v0.2.0 · Free for Windows 11</div>
          </div>
        </div>
        <h1>Copy-paste, finally effortless.</h1>
        <p class="lead">
          Keep every copy, image, and link in a floating Liquid Glass helper. Drag things in, drag them out to any app, queue batches, and extract text with offline OCR.
        </p>
        <div class="pills">
          <span class="pill">0.38 MB idle RAM</span>
          <span class="pill">2.2 MB installer</span>
          <span class="pill">100% local &amp; private</span>
        </div>
        <div class="cta-row">
          <a class="btn-primary" href="/download" download="MultiCopy-Setup.exe">
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M12 3v12" />
              <path d="m7 10 5 5 5-5" />
              <path d="M5 20h14" />
            </svg>
            Download for Windows 11
          </a>
          <a class="btn-secondary" href="/portable" download="MultiCopy.exe">Portable .exe (no install)</a>
        </div>
        <p class="note">
          First launch tip: if Windows SmartScreen appears, click <strong>More info → Run anyway</strong>. Uninstall anytime from Windows Settings → Apps.
        </p>
      </div>
      <div class="preview-frame">
        <img src="/preview.png" alt="MultiCopy optical Liquid Glass interface preview" />
      </div>
    </section>

    <section class="grid">
      <div class="glass card">
        <h3>Floating Liquid Glass <span class="kbd">Alt+V</span></h3>
        <p>Draggable, resizable, stays open until you close it, and pastes directly into your active cursor without stealing focus.</p>
      </div>
      <div class="glass card">
        <h3>Drag-In &amp; Drag-Out</h3>
        <p>Drag text, links, or lossless images to the right screen edge to copy. Drag any saved clip out into Discord, email, or editors.</p>
      </div>
      <div class="glass card">
        <h3>Categories &amp; Snippets</h3>
        <p>Drag clips onto category pills to organize, or press <span class="kbd">Ctrl+N</span> to save reusable snippets with <code>{{date}}</code> &amp; <code>{{time}}</code>.</p>
      </div>
      <div class="glass card">
        <h3>Quick Peek &amp; OCR <span class="kbd">Ctrl+Space</span></h3>
        <p>Preview full text, code, files, or crisp screenshots in a side glass card with 1-click Copy OCR text.</p>
      </div>
      <div class="glass card">
        <h3>Smart Transforms</h3>
        <p>Right-click any text clip to strip URL tracking params, single-line, change case, format JSON, or edit in place.</p>
      </div>
      <div class="glass card">
        <h3>Queue &amp; Snip <span class="kbd">Alt+Shift+S</span></h3>
        <p>Batch-copy with <span class="kbd">Ctrl+Shift+C</span> and paste in order with <span class="kbd">Ctrl+Shift+V</span>. Snip regions, OCR, or pick colors offline.</p>
      </div>
    </section>

    <section class="glass steps">
      <div><strong>1.</strong> Click <strong>Download for Windows 11</strong> above.</div>
      <div><strong>2.</strong> Open <strong>MultiCopy-Setup.exe</strong> (takes 1 second).</div>
      <div><strong>3.</strong> Press <span class="kbd">Alt+V</span> anytime to use it.</div>
    </section>

    <footer>
      Built in pure Rust · No accounts, no telemetry, no cloud ·
      <a href="/privacy">Privacy</a> ·
      <a href="https://github.com/nirmal-chhetri/MultiCopy" target="_blank" rel="noopener">Source code</a>
    </footer>
  </main>
</body>
</html>`;

const PRIVACY_HTML = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>MultiCopy — Privacy Policy</title>
  <link rel="icon" type="image/png" href="/logo.png" />
  <style>
    :root {
      color-scheme: dark;
      --bg: #080a0f;
      --text: rgba(248, 249, 252, 0.96);
      --text-dim: rgba(210, 216, 226, 0.80);
      --text-muted: rgba(154, 163, 180, 0.72);
    }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    body {
      min-height: 100vh;
      font-family: "Segoe UI Variable Text", "Segoe UI", system-ui, -apple-system, sans-serif;
      color: var(--text);
      background:
        radial-gradient(640px 420px at 18% 8%, rgba(59, 130, 246, 0.18), transparent 62%),
        radial-gradient(560px 400px at 84% 88%, rgba(96, 165, 250, 0.12), transparent 64%),
        var(--bg);
      display: flex;
      justify-content: center;
      padding: 48px 20px 64px;
      -webkit-font-smoothing: antialiased;
    }
    .glass {
      position: relative;
      width: 100%;
      max-width: 720px;
      border-radius: 22px;
      padding: 40px;
      background: linear-gradient(135deg, rgba(255, 255, 255, 0.10) 0%, rgba(255, 255, 255, 0.03) 40%, rgba(160, 200, 255, 0.05) 100%);
      backdrop-filter: blur(28px) saturate(160%);
      -webkit-backdrop-filter: blur(28px) saturate(160%);
      border: 1px solid rgba(255, 255, 255, 0.16);
      box-shadow: 0 24px 60px rgba(0, 0, 0, 0.45), inset 0 1px 0 rgba(255, 255, 255, 0.28);
      line-height: 1.65;
    }
    h1 { font-size: 30px; letter-spacing: -0.025em; margin-bottom: 6px; }
    .meta { font-size: 13px; color: var(--text-muted); margin-bottom: 28px; }
    h2 { font-size: 17px; margin: 24px 0 8px; color: var(--text); }
    p, li { font-size: 14.5px; color: var(--text-dim); }
    ul { padding-left: 20px; display: flex; flex-direction: column; gap: 6px; }
    code { font-family: "Cascadia Mono", ui-monospace, monospace; font-size: 13px; color: #93c5fd; }
    a { color: #93c5fd; text-decoration: none; }
    a:hover { text-decoration: underline; }
    .back { display: inline-block; margin-top: 30px; font-size: 13.5px; }
  </style>
</head>
<body>
  <main class="glass">
    <h1>MultiCopy — Privacy Policy</h1>
    <p class="meta">Effective date: December 31, 2026 · Developer: Nirmal Chhetri</p>

    <h2>Summary</h2>
    <p>MultiCopy does <strong>not</strong> collect, store on external servers, sell, or share any personal data. There are no accounts, no analytics, no telemetry SDKs, no crash uploaders, and no advertisements.</p>

    <h2>Local Storage Only</h2>
    <ul>
      <li>Clipboard history, saved snippets, categories, image thumbnails, and OCR-extracted text are stored strictly on your own device under <code>%LOCALAPPDATA%\MultiCopy</code>.</li>
      <li>Screen OCR runs 100% offline using Windows' built-in <code>Windows.Media.Ocr</code> engine.</li>
      <li>MultiCopy respects Windows clipboard exclusion flags (<code>ExcludeClipboardContentFromMonitorProcessing</code> and <code>CanIncludeInClipboardHistory</code>) and skips common password managers automatically.</li>
    </ul>

    <h2>Network Usage</h2>
    <p>MultiCopy does not send your clipboard data over the internet. The only optional outbound network request occurs when you explicitly drag a remote web image URL (<code>https://</code>) onto the Right-Edge Drop Shelf, solely to download that image directly to your local clipboard.</p>

    <h2>Deleting Your Data</h2>
    <p>You can clear unpinned history anytime from the MultiCopy tray icon menu, delete individual clips inside the app, or remove all stored local data by deleting the <code>%LOCALAPPDATA%\MultiCopy</code> folder.</p>

    <h2>Contact &amp; Open Source</h2>
    <p>Full source code is available for inspection at <a href="https://github.com/nirmal-chhetri/MultiCopy" target="_blank" rel="noopener">github.com/nirmal-chhetri/MultiCopy</a>. Questions or privacy inquiries can be submitted via GitHub Issues.</p>

    <a class="back" href="/">← Back to MultiCopy</a>
  </main>
</body>
</html>`;

async function proxyStream(request, url, headersInit) {
  const upstreamMethod = request.method === "HEAD" ? "HEAD" : "GET";
  const upstream = await fetch(url, {
    method: upstreamMethod,
    redirect: "follow",
    headers: {
      "User-Agent": "MultiCopy-Download-Worker/1.0",
    },
  });

  if (!upstream.ok) {
    return new Response("Upstream file unavailable", { status: upstream.status });
  }

  const headers = new Headers(headersInit);
  const contentLength = upstream.headers.get("content-length");
  if (contentLength) {
    headers.set("Content-Length", contentLength);
  }
  const etag = upstream.headers.get("etag");
  if (etag) {
    headers.set("ETag", etag);
  }
  headers.set("X-Content-Type-Options", "nosniff");

  return new Response(request.method === "HEAD" ? null : upstream.body, {
    status: 200,
    headers,
  });
}

export default {
  async fetch(request) {
    const url = new URL(request.url);
    const path = url.pathname;
    const method = request.method;

    if (method !== "GET" && method !== "HEAD") {
      return new Response("Method Not Allowed", { status: 405 });
    }

    let response;
    if (path === "/" || path === "/index.html") {
      response = new Response(method === "HEAD" ? null : LANDING_HTML, {
        status: 200,
        headers: {
          "Content-Type": "text/html; charset=utf-8",
          "Cache-Control": "public, max-age=300",
          "X-Content-Type-Options": "nosniff",
        },
      });
    } else if (path === "/privacy" || path === "/privacy.html") {
      response = new Response(method === "HEAD" ? null : PRIVACY_HTML, {
        status: 200,
        headers: {
          "Content-Type": "text/html; charset=utf-8",
          "Cache-Control": "public, max-age=3600",
          "X-Content-Type-Options": "nosniff",
        },
      });
    } else if (path === "/download" || path === "/MultiCopy-Setup.exe") {
      response = await proxyStream(request, `${RELEASE_BASE}/MultiCopy-Setup.exe`, {
        "Content-Type": "application/octet-stream",
        "Content-Disposition": 'attachment; filename="MultiCopy-Setup.exe"',
        "Cache-Control": "public, max-age=300",
      });
    } else if (path === "/portable" || path === "/MultiCopy.exe") {
      response = await proxyStream(request, `${RELEASE_BASE}/MultiCopy.exe`, {
        "Content-Type": "application/octet-stream",
        "Content-Disposition": 'attachment; filename="MultiCopy.exe"',
        "Cache-Control": "public, max-age=300",
      });
    } else if (path === "/logo.png") {
      response = await proxyStream(request, `${ASSET_BASE}/logo.png`, {
        "Content-Type": "image/png",
        "Cache-Control": "public, max-age=86400",
      });
    } else if (path === "/preview.png") {
      response = await proxyStream(request, `${ASSET_BASE}/preview.png`, {
        "Content-Type": "image/png",
        "Cache-Control": "public, max-age=86400",
      });
    } else {
      response = new Response("Not Found", { status: 404 });
    }

    console.log(
      JSON.stringify({
        event: "request",
        method,
        path,
        status: response.status,
      }),
    );
    return response;
  },
};
