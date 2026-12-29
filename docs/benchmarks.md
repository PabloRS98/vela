# Vela Browser Benchmarks

> **Measured, not promised.** Every number added to this file must specify the exact build, hardware, Windows 11 build, methodology, and whether extensions were enabled.

## Target Budget (Windows 11 x64)

| Metric | Target | Current Measurement |
| --- | --- | --- |
| Cold window start | ≤ 150 ms | *Pending Phase 0 run* |
| Host Rust process (idle) | ≤ 30 MB PWS | *Pending Phase 0 run* |
| 1 empty active tab | ≤ 165 MB PWS | *Pending Phase 0 run* |
| 10 tabs (clean profile) | Tracked | *Pending Phase 0 run* |
| 50 tabs (48 hibernated + 2 active) | ≤ 450 MB PWS | *Pending Phase 1 run* |
| Windows installer (`.exe`) | ≤ 10 MB | *Pending Phase 4 run* |

## Methodology

Use [`packaging/scripts/bench_win11.ps1`](../packaging/scripts/bench_win11.ps1) on a clean profile with no extensions:

- **Private Working Set (PWS):** Resident exclusive physical memory across `vela.exe` and all child `msedgewebview2.exe` processes.
- **Private Commit Charge:** Total committed virtual memory backed by RAM or pagefile.
- **Cold start:** Time from process launch to first presented window frame (median of 5 runs, no pre-warmed resident process).

## Where Chrome, Edge, and Zen Still Win

Transparency matters. We explicitly document scenarios where incumbent browsers outperform Vela:

- **Single-click Chrome Web Store extensions:** Chrome, Edge, and Brave support full Chrome Web Store MV3 UI popups and toolbar badges. WebView2 Evergreen supports only unpacked local MV3 extensions without native toolbar UI.
- **Strict Widevine DRM compatibility:** Edge (PlayReady SL3000) and Chrome/Brave (Widevine) have broader streaming certification across all services than embedded WebView2 in some configurations.
- **MV2 extensions (uBlock Origin classic):** Firefox, LibreWolf, and Zen retain Manifest V2 support. Vela compensates with hybrid native blocking (`declarativeNetRequest` + `adblock-rust` FlatBuffers).
- **Mature multi-year ecosystem & mobile sync:** Established browsers ship native mobile companions and cloud sync; Vela v0.1 focuses on fast desktop productivity with open portable local state (JSON/SQLite).
