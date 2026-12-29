# Security Policy

## Scope

Vela Browser is an open source (MIT) desktop browser built in Rust for Windows 11.

- **In scope:** Vela's own Rust crates (`browser-core`, `engine-api`, `engine-webview2`, `platform-win`, `ui-win32`, `importer`, `app`, `updater`), IPC boundaries (Named Pipes, future `--headless --mcp` SSRF guards), update verification (`Minisign` + `Authenticode`), and Vela Store manifest/SHA-256 verification.
- **Out of scope (upstream):** Vulnerabilities inside Microsoft Edge WebView2 Runtime (Chromium/Blink/V8), which are patched automatically by Microsoft via the Evergreen runtime.

## Reporting a Vulnerability

Please **do not** open public issues for security vulnerabilities or attach raw crash dumps (`.dmp`) that may contain session tokens or sensitive memory.

Until a dedicated security email is published with the first public release, report vulnerabilities privately through GitHub's **Private Vulnerability Reporting** (Security Advisories) once the repository is public.

## Commitments

- **Zero telemetry:** Vela collects and transmits no usage analytics or automatic crash reports.
- **Anti-panic FFI boundaries:** Win32 window procedures and COM callbacks wrap execution in `std::panic::catch_unwind` to prevent undefined unwinding across C++/COM frames.
- **Supply chain:** Dependencies are checked with `cargo-deny` (`deny.toml`), releases include `.sha256` checksums, CycloneDX 1.6 SBOMs, and GitHub Artifact Attestations (`actions/attest`).
