# Vela Browser

> **Status:** Pre-Phase 0 — Architecture & specification complete. No external dependencies installed or source implementation started yet.

**Español:** [README.es.md](README.es.md)

Vela is an open source (MIT), ultralight desktop web browser for **Windows 11** written in **Rust**, designed from day one to port cleanly to **macOS** and **Linux** without rewriting the core.

## Philosophy

- **Ultralight RAM/CPU & Instant Startup:** Direct Win32/Direct2D/DirectComposition chrome (< 30 MB host PWS, ≤ 150 ms cold window start) and aggressive-smart tab hibernation.
- **Clean, Native UI:** Coherent Dark and Light modes synchronized with Windows 11 (Mica Alt, Acrylic popups, native Snap Layouts, `PerMonitorV2` HiDPI).
- **Privacy by Default:** Zero telemetry, zero bloat, zero bundled AI/crypto/feeds, hybrid ad/tracker blocking (`declarativeNetRequest` + `adblock-rust` FlatBuffers), HTTPS-First, curated URL parameter stripping, GPC, and `Autoconsent`.
- **Productivity-First:** Vertical sidebar with Compact Mode, Essentials, Pinned Tabs (with Reset URL), Workspaces bound to isolated Containers, 1-click Ephemeral sessions, 2-pane Split View, Command Palette with local FTS5 search, Glance/Quick Peek, opt-in Link Hinting, and opt-in quick mouse gestures.
- **Vela Store:** A lightweight, open GitHub-backed catalog (signed with Minisign Ed25519 + SHA-256 verification) for fast userscripts/styles, filter/theme packs, and verified WebView2-compatible MV3 extensions.

## Architecture Summary

Vela decouples all browser state and product logic inside a platform-agnostic `browser-core` crate (`Send + Sync`), communicating with `!Send` OS-specific web engine backends behind `engine-api`:

- **Windows 11 (v0.x):** `engine-webview2` (`webview2-com`, WebView2 Evergreen — 0 USD/year CI, < 10 MB installer, automatic Microsoft security patches, native H.264/PlayReady) + direct Win32/Direct2D chrome (`ui-win32` / `platform-win`).
- **macOS 14+ (planned):** `engine-wkwebview` (`objc2-web-kit`, partitioned `WKContentRuleList`, `interactionState`, Data Protection Keychain).
- **Linux (planned):** `engine-cef` or `engine-webkitgtk` via Flatpak + `oo7` Secret Service/portal.

## Documentation

- [Roadmap (Phases 0–4)](docs/roadmap.md)
- [Architecture & Technical Decisions](docs/architecture.md)
- [Privacy & Threat Model](docs/privacy-model.md)
- [License & Third-Party Notices](LICENSE)

## License

Vela Browser is licensed under the [MIT License](LICENSE). Microsoft Edge WebView2 Runtime is an external OS component provided by Microsoft and is not redistributed under MIT.
