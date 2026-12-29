# Vela Browser Architecture

This document records the core technical decisions for **Vela Browser** based on 2025–2026 empirical benchmarks, security maintenance realities, and cross-platform portability requirements (Windows 11 first, prepared for macOS 14+ and Linux).

## 1. Engine Decision Matrix (2026)

| Dimension | Rust + WebView2 Evergreen (`webview2-com`) | Rust + CEF (`cef-rs`) | Fork of Gecko (Zen/Floorp) | Fork of Chromium (Brave) | Servo 0.9 / Verso |
| --- | --- | --- | --- | --- | --- |
| Windows installer | **3–10 MB** | 120–207 MB | 91–116 MB | 168–175 MB | Experimental |
| Cold start (native UI) | **100–160 ms** | ~250–350 ms | Medium–slow | ~300–500 ms | Experimental |
| Base RAM (1 empty tab) | **140–166 MB PWS** (shares `msedge.dll`) | ~130–160 MB PWS (no shared DLLs) | 380–450 MB | 257–400 MB | ~1,063 MB (Speedometer) |
| 50 tabs (hibernated) | **~300 MB** (`TrySuspend`: 1–3 MB/tab) | ~1.8–2.2 GB (discard) | ~3.8 GB (active, 8-proc cap) | ~1.8–2.2 GB (discard) | Not viable |
| DRM & codecs (Win 11) | **PlayReady SL3000 + H.264/VP9/AV1** (Widevine inconsistent) | No H.264/AAC stock; **no Widevine VMP** (~$5k+) | H.264/AV1; Widevine requires VMP | No H.264/VMP stock | None |
| Extensions | Unpacked local MV3 only (no Chrome Web Store UI) | Full Chrome Web Store MV3 (Chrome-style) | Firefox AMO (MV2 + MV3) | Chrome Web Store MV3 | Userscripts only |
| CI/CD & security (1 dev) | **0 USD/year** (Microsoft patches 2,900+ CVEs/yr) | 0 USD (no H.264) or **886–1,771 USD/yr** | **256–1,011 USD/yr** (PGO 8h) | **2,430–4,860 USD/yr** | Verso archived; 19.8% BWA |
| Pure MIT compatible | **Yes** (OS runtime excluded) | Code yes (patent/LGPL caveats) | **No** (MPL-2.0 fork) | BSD-3 + patents | Yes |

**Decision:** Use **Microsoft Edge WebView2 Evergreen** via **`webview2-com`** directly (not `wry`, which lacks `TrySuspend`, fine-grained `ProfileName` control, `AcceleratorKeyPressed`, and future `WKContentRuleList`/`interactionState` APIs). Keep the engine behind `engine-api` so macOS (`engine-wkwebview`) and Linux (`engine-cef` or `engine-webkitgtk`) can be added without modifying `browser-core`.

## 2. Chrome UI Decision Matrix (Windows 11, 2026)

| Toolkit | License | Host Idle RAM (PWS) | Cold Start | Windows 11 Fit |
| --- | --- | --- | --- | --- |
| **Win32 + Direct2D/DirectWrite (`windows-rs`)** | MIT/Apache | **< 30 MB** (~28 MB measured) | **< 150 ms** (~146 ms) | Full DWM Mica Alt, Snap Layouts, zero airspace surprises |
| HTML/CSS markup-first (shared WebView2) | MIT | +40–60 MB renderer | ~350–500 ms | Fast iteration, extra permanent renderer process |
| `gpui` (v0.3.x) | Apache-2.0 | ~19–25 MB | Unverified (Intel UHD issues) | Missing Windows accessibility (AccessKit); experimental WebView2 |
| `slint` (v1.19.x) | GPLv3 / Royalty-Free | 14–21 MB (Skia-D3D/sw) | Fast | Not pure MIT (requires GPLv3 or mandatory attribution) |
| `iced` (v0.14.x) | MIT | **133–152 MB** (WGPU tax) | Unverified | Too heavy for ultralight target; `winit#3884` Snap Layouts gap |
| `egui` (v0.38.x) | MIT/Apache | **185–189 MB + 282 MB VRAM** | 1–7 s regressions (WGPU) | Too heavy and non-native |

**Decision:** **Direct Win32 + Direct2D / DirectWrite / DirectComposition** via `windows-rs` for Windows 11 (`ui-win32` + `platform-win`). This avoids the 130–190 MB "WGPU tax", hits the < 30 MB / ≤ 150 ms budget, and stays 100% MIT.

## 3. Cargo Workspace Dependency Graph

```mermaid
flowchart TD
    app["vela (crates/app)"]
    updater["vela-updater (crates/updater)"]
    core["browser-core"]
    api["engine-api"]
    wv2["engine-webview2"]
    win["platform-win"]
    ui["ui-win32"]
    imp["importer"]

    app --> core
    app --> api
    app --> wv2
    app --> win
    app --> ui
    app --> imp
    wv2 --> api
    ui --> core
    ui --> win
    imp --> core
    core --> api
```

## 4. Eight Day-1 Cross-Platform Invariants

1. **Thread affinity isolation:** `browser-core` is strictly `Send + Sync`. Web engines (`!Send`: Win32 COM STA, macOS `@MainActor`, GTK `GMainContext`) run on the OS UI thread behind `EngineCommand` / `EngineEvent` channels.
2. **List-driven content blocking:** `browser-core` emits `ContentFilterUpdate` (not mandatory synchronous HTTP callbacks). Windows/CEF/WebKitGTK evaluate natively; macOS compiles partitioned `WKContentRuleList` JSON (≤ 150,000 rules each, duplicated global exceptions).
3. **4-state tab hibernation with opaque blobs:** `Active` → `Warm` → `Cold(OpaqueSessionBlob)` → `Discarded`, with `min_hibernate_threshold_mb` in `EngineCapabilities` (prevents inflating light tabs on macOS where WKWebView `COLD` floors around 39 MB).
4. **UUID-keyed flat profiles:** Every profile/container uses `ProfileId(Uuid)` mapped to a single-level subdirectory under one root (satisfies `WKWebsiteDataStore(forIdentifier:)`, `ERROR_DELETE_PENDING` avoidance in WebView2, and `CefRequestContext` 1-level cache validation).
5. **Explicit overlay occlusion hook:** `set_overlay_occluded(tab, bool)` lets windowed backends coordinate popups or poster-freeze while OSR backends ignore it.
6. **`SecretStore` trait abstraction:** Maps to DPAPI/TPM 2.0 on Windows, Data Protection Keychain on macOS, and `oo7` (`org.freedesktop.portal.Secret` / Secret Service) on Linux/Flatpak.
7. **HTML/CSV as first-class import:** Avoids demanding Full Disk Access (TCC) on macOS or `$HOME` sandbox escapes on Flatpak; direct SQLite/SNSS/`mozLz4` reading is an optional non-sandboxed accelerator.
8. **Updater feature-gate:** The self-updater lives behind the `self-updater` Cargo feature and detects package-manager ownership (Winget, Scoop, Store, Homebrew, Flatpak) at runtime.

## 5. Key Windows 11 Engineering Patterns

- **Airspace resolution:** Standard `HWND` WebView2 hosting preserves Precision Touchpad, IME, GPU performance, and PlayReady DRM. Floating overlays (Command Palette, Glance, context menus, extension `options.html`) render in **owned Win32 `WS_POPUP` windows** (`WS_EX_TOOLWINDOW`, Acrylic backdrop, `SWP_NOOWNERZORDER`, `WM_NCACTIVATE` suppression).
- **Hybrid ad blocking:** Network blocking runs inside an internal unpacked MV3 `declarativeNetRequest` extension (Chromium's multithreaded Network Service, 0 COM hops, avoiding the 4–6 s upload stall on `WebResourceRequested("*")`). Cosmetic CSS and `document_start` scriptlets run via `adblock-rust` v0.13+ (FlatBuffers).
- **Single-writer DPI (`PerMonitorV2`):** Embed `http://` XML namespace manifest + `COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS` + `ShouldDetectMonitorScaleChanges = TRUE` so WebView2 alone updates `RasterizationScale` during cross-monitor drags.
- **Zero white flash:** `DWMWA_CLOAK = TRUE` until first present + `ICoreWebView2ControllerOptions3::put_DefaultBackgroundColor` + `PreferredColorScheme` + pre-warmed hidden tab controller for `Ctrl+T`.
