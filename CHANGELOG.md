# Changelog

All notable changes to **Vela Browser** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- Standardized repository hygiene for the `pablors.net` ecosystem (`.github/FUNDING.yml`, `CHANGELOG.md`, release badges, download table, Buy Me a Coffee links).
- Normalized release artifact naming to `Vela_<version>_<os>_<arch>.<ext>` while keeping legacy fallback support in `updater`.

## [0.1.1] - 2026-12-30

### Added
- Windows x64 release workflow with `SHA256SUMS.txt`, Inno Setup installer, portable zip, and build provenance attestations.
- Self-updater (`vela-updater.exe`) checking GitHub Releases with strict fail-closed `SHA-256` verification.
- Buy Me a Coffee support link.

## [0.1.0] - 2026-12-29

### Added
- Initial architecture and Rust workspace (`browser-core`, `engine-api`, `engine-webview2`, `platform-win`, `ui-win32`, `importer`, `app`, `updater`).
- Security policy (`SECURITY.md`) and `cargo-deny` configuration (`deny.toml`).
