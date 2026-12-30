# Vela Browser Roadmap

This roadmap defines the phased plan for **Vela Browser** (`vela`), a Windows-first open source (MIT) desktop browser written in Rust with clean architectural readiness for macOS and Linux.

## Performance Budget (Windows 11 x64)

| Metric | Target | Notes |
| --- | --- | --- |
| Cold window start | ≤ 150 ms | Native Win32/Direct2D chrome; lazy WebView2 init |
| Host Rust process (idle) | ≤ 30 MB PWS | No WGPU tax, no secondary WebView chrome |
| 1 empty active tab | ≤ 165 MB PWS | Shared `msedge.dll` + single `CoreWebView2Environment` |
| 50 tabs (48 hibernated + 2 active) | ≤ 450 MB PWS | 3-state hibernation (`TrySuspend` + `Close()`) |
| Windows installer | ≤ 10 MB | Per-user non-UAC `.exe` using WebView2 Evergreen |

---

## Phase 0 — Base Architecture, Navigable MVP & Performance Budget

**Goal:** A native Windows 11 window backed by decoupled `browser-core`, `engine-api`, and `engine-webview2` crates, capable of basic multi-tab browsing with automated RAM/CPU/startup measurements from day one.

- Cargo workspace setup (`resolver = "2"`, release profile tuned for size and LTO).
- CI workflow on GitHub Actions (`cargo fmt`, `cargo clippy -- -D warnings`, `cargo test` on `browser-core`, `cargo deny check` via `deny.toml`).
- Security & benchmark hygiene: `SECURITY.md`, `deny.toml`, `docs/benchmarks.md` ("Measured, not promised"), `panic = "unwind"` with `std::panic::catch_unwind` at Win32/COM FFI boundaries.
- Native Win32/Direct2D/DirectWrite window (`windows-rs`):
  - `PerMonitorV2` DPI awareness manifest (using `http://` XML namespace to prevent silent downgrade).
  - Custom frameless titlebar with `WM_NCCALCSIZE` (handling `IsZoomed` and auto-hide taskbar).
  - Native Windows 11 Snap Layouts (`WM_NCHITTEST` → `HTMAXBUTTON`, absorbing `WM_NCLBUTTONDOWN`).
  - Zero white flash in dark mode (`DWMWA_CLOAK` until first present + `ICoreWebView2ControllerOptions3::put_DefaultBackgroundColor`).
- Single hardened `CoreWebView2Environment` (lazy initialization, flags mitigating synchronous SmartScreen, Watson crash uploads, and OneAuth).
- Basic navigable MVP: address bar with full URL, back/forward/reload, multiple tabs, async `AcceleratorKeyPressed` shortcut dispatch via `PostMessageW`, and `NewWindowRequested` handling.
- Local benchmark scripts in `packaging/scripts/` measuring cold start, PWS, Commit Charge, and CPU at 1, 10, and 50 tabs on Windows 11.

---

## Phase 1 — Differential Productivity UX

**Goal:** Ship the daily productivity features that justify switching from Chrome, Edge, or Zen without imposing a novelty tax.

- **Layout:** Vertical tab sidebar by default (with optional auto-hiding Compact Mode) + slim top bar keeping the full URL always visible.
- **First-Run Search & New Tab:** Clean first-run search engine selector (DuckDuckGo, Brave Search, Startpage, Google, Kagi/Custom — zero monetization deals) + minimal New Tab page (search bar + local favorites only).
- **Sidebar hierarchy:** Global *Essentials*, *Pinned Tabs* (with "Reset to original URL"), and active tabs.
- **Workspaces & Containers:** Named Workspaces bound to real isolated `CoreWebView2Profile` containers using immutable internal UUIDs (avoiding `ERROR_DELETE_PENDING`).
- **1-Click Ephemeral Session:** Temporary `temp` container (`Ctrl+Shift+E`) purged on close.
- **2-Pane Split View:** Side-by-side tabs (`Ctrl+Shift+S` or drag-to-edge) with atomic `BeginDeferWindowPos` resizing.
- **Command Palette (`Ctrl+K`, configurable) & Local FTS5:** Owned `WS_POPUP` floating palette searching tabs, workspaces, bookmarks, history, commands, and full-text visited page content (SQLite FTS5, normal mode only — disabled in ephemeral sessions).
  - Single-character prefixes: `>` actions, `@` open tabs, `/` history & bookmarks, `?` forced web search.
  - Keyboard ergonomics: `↑`/`↓` or `Ctrl+N`/`Ctrl+P`, `Shift+Enter` to open in background, cascading `Esc`, IME-safe.
  - Clean density: 1 line per result, max 7 rows, `kbd` shortcut badge shown only on the active row.
- **Native Markdown / Obsidian Clipper (`Alt+Shift+O`, opt-in):** Zero-dependency clipper that extracts active selection, articles, threads, or clean bookmarks from the current tab, strips sensitive/tracking URL parameters (`token`, `secret`, `api_key`, `utm_*`), and writes clean YAML-frontmatter Markdown notes atomically to a user-configured local vault/folder (with `obsidian://new` fallback).
- **Glance / Quick Peek (`Alt+Click`) & External Mini-Window:** Modal preview promotable to a full tab, plus lightweight ephemeral windows for external OS links (both rendered as owned `WS_POPUP` windows with Acrylic to bypass Win32 airspace).
- **Aggressive-Smart 3-State Hibernation:**
  - `Active` → `TrySuspend` at 5 min (or 90 s when > 10 tabs; `60 s` in inactive Workspaces).
  - `Suspended` → `Discarded` (`Close()` + SQLite state) at 30 min (`10 min` in inactive Workspaces) or under `ullAvailPageFile` Commit pressure.
  - Anti-thrashing grace (`120 s` post-wake, `+60 s` post-audio), deterministic eviction score with hysteresis under memory pressure, and 7-day auto-archive of unpinned `Discarded` tabs (searchable via `Ctrl+K`).
  - Protects audio playback, active Split View panels, pinned tabs, and dirty forms.
- **Shortcuts & Input:** 100% standard Windows/Chrome shortcuts by default, plus opt-in **Link Hinting** and opt-in configurable **quick mouse gestures**.
- **Open Portable Persistence:** Human-readable JSON/Markdown + SQLite state with automatic pre-update backups (zero mandatory account, zero lock-in), crash-loop protection (`clean_shutdown` + `crash_streak >= 2` forcing all restored tabs to `Discarded`), and SQLite hygiene (`PRAGMA trusted_schema = OFF`, `PRAGMA quick_check(1)`, `VACUUM INTO` pre-migration backups, `PRAGMA wal_checkpoint(TRUNCATE)` on clean exit).

---

## Phase 2 — Privacy, Ad/Tracker Blocking & Security

**Goal:** Strong, pragmatic privacy by default without breaking modern web apps or stalling the UI thread.

- **Hybrid Ad & Tracker Blocking (zero UI-thread stalls):**
  - Internal unpacked MV3 `declarativeNetRequest` extension executing in Chromium's multithreaded Network Service (0 COM hops, avoiding the 4–6 s `WebResourceRequested("*")` upload stall).
  - `adblock-rust` v0.13+ (FlatBuffers zero-copy) for cosmetic CSS filtering and `document_start` scriptlets.
  - Quick per-domain toggle directly in the address bar.
- **Navigation Hygiene:** HTTPS-First by default, curated URL parameter stripping protecting SAML/OAuth flows + manual "Copy Clean Link", Global Privacy Control (GPC), and automatic cookie banner rejection (`Autoconsent`).
- **Workspace Routing Rules:** Lightweight declarative rules (`*.company.com → Work`, `auto_sleep`, `pin`) and an option to open external OS links in a neutral/ephemeral Workspace (protecting sensitive Workspaces such as banking).
- **WebRTC Policy:** `default_public_interface_only` by default + opt-in Strict VPN mode (`disable_non_proxied_udp`).
- **Passkeys & No Custom Password Manager:** Native Windows 11 24H2+ Passkey providers (Windows Hello, 1Password, Bitwarden via OS broker) + defensive `mediation: 'conditional'` patch mitigating WebView2 crash bug #5851.
- **Extensibility Foundation (for Vela Store):**
  - Experimental unpacked local MV3 extension loader (`AddBrowserExtension`, opening `options.html` in an auxiliary `WS_POPUP` window).
  - Native userscripts & per-site CSS engine (`ScriptWorld::Isolated`).
  - `vela-module.json` manifest specification and SHA-256 verification.
- **Optional Local Encryption:** Opt-in SQLCipher encryption for local Vela databases (key wrapped with DPAPI / TPM 2.0 CNG + `zeroize` in memory).
- **1-Click Read-Only Importer:** Bookmarks, history, and open tabs from Chrome, Edge, Brave (`SNSS v3`), Firefox/Zen (`mozLz4`), and portable HTML/CSV — never accessing App-Bound Encryption files (`Cookies`, `Login Data`, `Local State`).
- **Zero-Telemetry Crash Diagnostics:** Out-of-process local minidumps (`crash-handler` + `minidumper`) with manual export and clear privacy warnings (never uploading automatically).

---

## Phase 3 — Visual Polish (Dark/Light), Performance & Stability

**Goal:** Native Windows 11 craftsmanship, consistent Dark/Light theming, and rock-solid long-session stability.

- **Visual Direction:** Native Windows 11 **Fluent 2** aesthetic — Mica Alt, Segoe UI Variable, system accent color, clean and compact density (Vigía / Windows Terminal style).
- **Live Theme & Accent Sync:** Dark and Light modes synchronized with Windows 11 (`ImmersiveColorSet`, `UISettings`, `PreferredColorScheme`).
- **Materials & System Integration:** Mica Alt (`DWMSBT_TABBEDWINDOW`) on the main window, Acrylic (`DWMSBT_TRANSIENTWINDOW`) on owned `WS_POPUP` overlays, dark Win32 system menu (`uxtheme` ordinals 135/136).
- **Multi-Monitor Fractional HiDPI:** Single-writer DPI handling verified across `100%`, `125%`, `150%`, and `200%` displays (`COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS`, `ShouldDetectMonitorScaleChanges = TRUE`).
- **Instant New Tab:** Pre-warmed hidden WebView2 controller for flash-free `Ctrl+T`.
- **OS Default Browser & IPC:** Clean `HKCU` registration respecting `UCPD.sys` (launching `ms-settings:defaultapps`), Single-Instance IPC (`Local\` Mutex + Named Pipe + `AllowSetForegroundWindow`), and Windows 11 `Accelerated App Launches`.
- **Power & Memory Governance:** EcoQoS applied strictly to occluded non-media/non-WebRTC renderers + Win32 window occlusion checks.
- **Stress Testing:** 50+ tab soak tests, GDI/COM handle leak audits, GPU/renderer crash recovery, and UI Automation accessibility pass.

---

## Phase 4 — Packaging, Auto-Updater, Vela Store UI & Cross-Platform Expansion

**Goal:** Frictionless GitHub distribution, safe updates, curated module store, and expansion to macOS and Linux.

- **Release Pipeline (GitHub Actions, x64 & ARM64):**
  - Per-user non-UAC installer (Inno Setup 7 / NSIS `.exe`) + portable `.zip`.
  - `.sha256` checksums, CycloneDX 1.6 SBOM, and `actions/attest` SLSA provenance.
- **0 €/year Signing & Channels:**
  - Microsoft Store (MSIX — free for individuals, no SmartScreen warnings).
  - Winget (`microsoft/winget-pkgs`) and a Scoop bucket (`BucketTemplate` with `persist`).
  - Apply for SignPath Foundation (free OSS signing) once public traction is established.
  - Pre-release audit under Windows 11 Smart App Control (Event IDs 3076/3077).
- **Secure Auto-Updater (`vela-updater.exe`):**
  - Minisign (Ed25519) + Authenticode verification, crash-safe `rename-self-aside` / `sweep()`.
  - Guarded by Cargo feature `self-updater`; auto-disabled when managed by Winget, Scoop, or Store.
  - Strict privacy: no cookies or identifying headers; manual check option.
- **Vela Store UI:**
  - Fast, native 1-click catalog backed by a static Minisign-signed `registry.json` hosted on GitHub.
  - Hosts three module classes: (1) lightweight userscripts/CSS styles, (2) declarative privacy/theme/gesture packs, and (3) verified WebView2-compatible MV3 extensions.
- **Opt-In Headless Agent Mode (`vela --headless --mcp`):**
  - Compiled behind the Cargo feature `mcp` (zero overhead in standard desktop builds).
  - Drives WebView2 via internal COM `CallDevToolsProtocolMethod` (no open `--remote-debugging-port` TCP socket).
  - Ephemeral profile by default with strict SSRF guards blocking loopback, link-local metadata (`169.254.169.254`), and private LAN ranges unless explicitly allowed.
- **Cross-Platform Ports:**
  - **macOS 14+:** `crates/engine-wkwebview` (`objc2-web-kit`, partitioned `WKContentRuleList` ≤ 150k rules, `interactionState`, `WKWebsiteDataStore(forIdentifier:)`, Data Protection Keychain).
  - **Linux:** `crates/engine-cef` or `crates/engine-webkitgtk` via Flatpak + `oo7` (`org.freedesktop.portal.Secret`).
  - **CI & Releases:** Once `engine-wkwebview` and `engine-webkitgtk`/`engine-cef` exist, add them to `.github/workflows/ci.yml` and `.github/workflows/release.yml` to publish `.dmg` and `.AppImage`/`.deb` alongside Windows in a unified `SHA256SUMS.txt`.

---

## Explicit v0.1 Non-Goals

- Forking Chromium or Gecko.
- Custom sync servers or mandatory user accounts.
- Custom built-in password manager (delegated to OS Passkeys and external managers).
- Injected JavaScript anti-fingerprinting shims (counterproductive due to WebWorker/`OffscreenCanvas` detection).
- Bundled AI assistants, crypto wallets, RSS readers, mail clients, or news feeds.
