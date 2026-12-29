# Vela Browser Privacy & Threat Model

Vela prioritizes **honest, verifiable privacy by default** without breaking everyday websites or making claims that the underlying OS web runtime cannot keep.

## 1. What Vela Enforces by Default

- **Zero Vela Telemetry:** Vela itself collects, transmits, or sells zero usage metrics, analytics, or crash telemetry.
- **Hardened WebView2 Environment (Windows 11):**
  - `put_IsCustomCrashReportingEnabled(true)` — disables Watson crash uploads to Microsoft.
  - `IsReputationCheckingRequired = false` and `--disable-features=msSmartScreenProtection` — disables synchronous SmartScreen URL checks (transparently documented as a speed/privacy trade-off).
  - `put_AllowSingleSignOnUsingOSPrimaryAccount(false)` and OneAuth disable flags (`msOneAuthWAM`, `msLazyLoadOneAuthInWebView`, `msLoadOneAuthInBackground`, `msForceOneAuthWAM`).
  - `put_ExclusiveUserDataFolderAccess(true)` and disabled native autofill / password autosave.
  - `PreferredTrackingPreventionLevel = Strict`, `ThirdPartyStoragePartitioning`, `RendererAppContainer`.
- **Hybrid Ad & Tracker Blocking:**
  - Internal MV3 `declarativeNetRequest` rules running in the Network Service.
  - `adblock-rust` v0.13+ (FlatBuffers) cosmetic CSS and `document_start` scriptlets, with trusted scriptlets restricted to verified SHA-256 lists.
  - Quick per-domain shield toggle to recover from broken sites.
- **Navigation Hygiene:**
  - HTTPS-First (local/intranet hosts exempt).
  - Curated URL parameter stripping (preserving SAML/OAuth parameters such as `RelayState` and `SAMLRequest`) plus a manual "Copy Clean Link" action.
  - Global Privacy Control (`navigator.globalPrivacyControl = true`).
  - Automatic cookie banner rejection (`Autoconsent`).
  - WebRTC `default_public_interface_only` by default (+ opt-in Strict VPN mode with `disable_non_proxied_udp`).
- **Ephemeral Isolation:**
  - Named Workspaces map to isolated `CoreWebView2Profile` UUID containers.
  - Ephemeral (`temp`) sessions purge browsing data on close and never write to the FTS5 history index.
- **Zero-Telemetry Diagnostics:**
  - Out-of-process local minidumps (`crash-handler` + `minidumper`) stored in `%LOCALAPPDATA%\Vela\crashes\` (rotated to 5–10 files).
  - Export is strictly manual and warns users that raw `.dmp` files may contain session tokens or sensitive memory.

## 2. Transparent OS Runtime Boundaries

Because Vela v0.x runs on **Microsoft Edge WebView2 Evergreen** (Windows 11):

- **Residual Microsoft traffic:** Even with API hardening and flags, WebView2 may still contact Microsoft's Experimentation and Configuration Service (`config.edge.skype.com`) and emit mandatory OS-level diagnostic events that third-party apps cannot fully disable. Vela **does not** claim "zero Microsoft traffic" on WebView2.
- **No JS anti-fingerprinting shims:** Injecting JavaScript overrides for `Canvas`, `WebGL`, or `Navigator` is intentionally avoided. Modern detectors compare main-thread values against `Blob` WebWorkers and `OffscreenCanvas`, making shims detectable and paradoxically more unique.
- **SmartScreen / Smart App Control (Windows 11):** Windows itself transmits file hashes, download origins, and certificate metadata to Microsoft when verifying executables at launch. This is an OS-level mechanism outside Vela's control.

## 3. Data Import Boundaries

Vela's 1-click importer reads **only unencrypted local artifacts** (bookmarks, history, open tabs via `SNSS v3` and `mozLz4`, and portable HTML/CSV). It **never** reads, decrypts, or hooks `Local State`, `Cookies`, `Login Data`, or `key4.db` protected by App-Bound Encryption or NSS.

## 4. Vela Store Security Model

- All modules are distributed via a static GitHub `registry.json` signed with **Minisign (Ed25519)**.
- Every downloaded module package must pass **SHA-256 verification** before extraction or registration.
- Modules execute strictly inside the web sandbox (isolated userscript world or unpacked MV3 `AddBrowserExtension`), declare explicit host match patterns (`matches`), and have **zero access to native Rust APIs**.

## 5. Self-Updater Privacy

When enabled (and automatically disabled on Winget, Scoop, Microsoft Store, Homebrew, and Flatpak installs), `vela-updater` fetches a static channel manifest over HTTPS with **no cookies and no identifying headers**, verifies both Minisign (Ed25519) and Authenticode signatures, and allows switching to manual-only checks in Settings.
