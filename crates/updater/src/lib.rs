//! Fail-closed GitHub Releases auto-updater for Vela Browser on Windows.
//!
//! Uses native WinHTTP with TLS 1.2+, cookies disabled, SemVer 2.0.0 comparison
//! (including numeric pre-release ordering), mandatory `SHA256SUMS.txt` integrity
//! verification, development `\target\` build guard, crash-safe hot-swap
//! (`<app>.new.exe` / `<app>.old.exe`), and `HKCU` Uninstall `DisplayVersion` sync.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES,
    WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

pub const GITHUB_LATEST_API_URL: &str =
    "https://api.github.com/repos/PabloRS98/vela/releases/latest";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/PabloRS98/vela/releases/latest";
pub const WEBSITE_URL: &str = "https://pablors.net";
pub const BUY_ME_A_COFFEE_URL: &str = "https://buymeacoffee.com/pablors";
const ALLOWED_DOWNLOAD_PREFIX: &str = "https://github.com/PabloRS98/vela/releases/download/";
const UNINSTALL_REG_PATHS: &[&str] = &[
    "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Vela",
    "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{8E9D5C4A-6B2F-4F7A-9B3E-2D8F1C4A7E90}_is1",
];
const MAX_DOWNLOAD_BYTES: usize = 100 * 1024 * 1024;
const READ_CHUNK_SIZE: usize = 32 * 1024;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub asset_name: String,
    pub asset_url: String,
    pub sha256sums_url: Option<String>,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    Available(UpdateInfo),
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

struct WinHttpHandle(*mut c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Parses a SemVer 2.0.0 string, stripping an optional leading `v`/`V`.
pub fn parse_semver(raw: &str) -> Result<Version, String> {
    let trimmed = raw
        .trim()
        .strip_prefix('v')
        .or_else(|| raw.trim().strip_prefix('V'))
        .unwrap_or_else(|| raw.trim());
    Version::parse(trimmed).map_err(|e| format!("Invalid SemVer version '{raw}': {e}"))
}

/// Returns `true` if `latest` is strictly greater than `current` under SemVer 2.0.0.
pub fn is_newer(current: &str, latest: &str) -> Result<bool, String> {
    Ok(parse_semver(latest)? > parse_semver(current)?)
}

/// Parses a `SHA256SUMS.txt` file into a map of `filename -> lowercase sha256 hex`.
pub fn parse_sha256sums(contents: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_name) = parts.next() else {
            continue;
        };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = raw_name.strip_prefix('*').unwrap_or(raw_name).trim();
        if !name.is_empty() {
            map.insert(name.to_string(), hash.to_ascii_lowercase());
        }
    }
    map
}

/// Computes the lowercase hexadecimal SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Verifies `data` matches `expected_hex` (case-insensitive trimmed).
pub fn verify_sha256(data: &[u8], expected_hex: &str) -> bool {
    sha256_hex(data).eq_ignore_ascii_case(expected_hex.trim())
}

/// Only allows HTTPS downloads from this repository's GitHub Releases.
pub fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with(ALLOWED_DOWNLOAD_PREFIX)
}

/// Blocks auto-updates when running from a Cargo `\target\` development folder.
pub fn is_dev_build_path(exe_path: &Path) -> bool {
    let lower = exe_path.to_string_lossy().to_ascii_lowercase();
    lower.contains("\\target\\") || lower.contains("/target/")
}

/// Returns the external package manager name if `exe_path` is managed externally.
pub fn managed_install_reason(exe_path: &Path) -> Option<&'static str> {
    if exe_path
        .parent()
        .is_some_and(|dir| dir.join(".managed").exists())
    {
        return Some("external package manager (.managed)");
    }
    let normalized = exe_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('\\', "/");
    if normalized.contains("/windowsapps/") {
        return Some("Microsoft Store");
    }
    if normalized.contains("/scoop/apps/") || normalized.contains("/scoop/shims/") {
        return Some("Scoop");
    }
    if normalized.contains("/microsoft/winget/packages/") {
        return Some("Winget");
    }
    if normalized.contains("/homebrew/")
        || normalized.contains("/cellar/")
        || normalized.contains("/linuxbrew/")
    {
        return Some("Homebrew");
    }
    if normalized.starts_with("/app/") || std::env::var_os("FLATPAK_ID").is_some() {
        return Some("Flatpak");
    }
    None
}

/// Detects externally managed installations (Winget, Scoop, Store, Homebrew, Flatpak, or `.managed`).
pub fn is_managed_install(exe_path: &Path) -> bool {
    managed_install_reason(exe_path).is_some()
}

/// Returns the reason self-updates are disabled for `exe_path`, if any.
pub fn self_update_disabled_reason(exe_path: &Path) -> Option<&'static str> {
    if is_dev_build_path(exe_path) {
        return Some("development build (target/)");
    }
    managed_install_reason(exe_path)
}

fn new_exe_path_for(target: &Path) -> PathBuf {
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "vela".to_string());
    target.with_file_name(format!("{stem}.new.exe"))
}

fn old_exe_path_for(target: &Path) -> PathBuf {
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "vela".to_string());
    target.with_file_name(format!("{stem}.old.exe"))
}

fn broken_exe_path_for(target: &Path) -> PathBuf {
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "vela".to_string());
    target.with_file_name(format!("{stem}.broken.exe"))
}

fn pending_marker_path_for(target: &Path) -> PathBuf {
    let stem = target
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "vela".to_string());
    target.with_file_name(format!("{stem}.update-pending"))
}

fn rollback_from_backup(target: &Path, prev_version: &str) -> Result<(), String> {
    let backup = old_exe_path_for(target);
    if !backup.exists() {
        return Err(format!(
            "Backup executable not found: '{}'",
            backup.display()
        ));
    }
    let broken = broken_exe_path_for(target);
    if broken.exists() {
        let _ = fs::remove_file(&broken);
    }
    if target.exists() {
        let _ = fs::rename(target, &broken);
    }
    // Use copy (not rename) so a watcher running from `vela.old.exe` can restore `vela.exe`.
    if let Err(err) = fs::copy(&backup, target) {
        if broken.exists() {
            let _ = fs::rename(&broken, target);
        }
        return Err(format!(
            "Failed to restore '{}' from '{}': {err}",
            target.display(),
            backup.display()
        ));
    }
    let pending = pending_marker_path_for(target);
    let _ = fs::remove_file(pending);
    update_uninstall_display_version(prev_version);
    Ok(())
}

fn swap_binary_atomic(target: &Path, staged_new: &Path) -> Result<(), String> {
    let backup = old_exe_path_for(target);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }

    fs::rename(target, &backup)
        .map_err(|e| format!("Failed to rename '{}' to backup: {e}", target.display()))?;

    if let Err(err) = fs::rename(staged_new, target) {
        let _ = fs::rename(&backup, target);
        let _ = fs::remove_file(staged_new);
        return Err(format!(
            "Failed to move '{}' to '{}' (rolled back): {err}",
            staged_new.display(),
            target.display()
        ));
    }

    Ok(())
}

fn update_uninstall_display_version(version: &str) {
    if std::env::var_os("VELA_NO_REGISTRY_UPDATE").is_some() {
        return;
    }
    let wide_val: Vec<u16> = version.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(wide_val.as_ptr() as *const u8, wide_val.len() * 2) };

    for key_path in UNINSTALL_REG_PATHS {
        let subkey = HSTRING::from(*key_path);
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let opened =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut hkey) };
        if opened.is_ok() {
            unsafe {
                let _ = RegSetValueExW(hkey, w!("DisplayVersion"), None, REG_SZ, Some(bytes));
                let _ = RegCloseKey(hkey);
            }
        }
    }
}

fn http_get_bytes(url: &str, accept_github_json: bool) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err(format!("Refusing non-HTTPS URL: {url}"));
    }

    let url_h = HSTRING::from(url);
    let mut host_buf = vec![0u16; 256];
    let mut path_buf = vec![0u16; 2048];
    let mut extra_buf = vec![0u16; 2048];

    let mut parts = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: PWSTR(host_buf.as_mut_ptr()),
        dwHostNameLength: host_buf.len() as u32,
        lpszUrlPath: PWSTR(path_buf.as_mut_ptr()),
        dwUrlPathLength: path_buf.len() as u32,
        lpszExtraInfo: PWSTR(extra_buf.as_mut_ptr()),
        dwExtraInfoLength: extra_buf.len() as u32,
        ..Default::default()
    };

    unsafe {
        WinHttpCrackUrl(&url_h, 0, &mut parts)
            .map_err(|e| format!("WinHttpCrackUrl failed for '{url}': {e}"))?;
    }

    let host_str = String::from_utf16_lossy(&host_buf[..parts.dwHostNameLength as usize]);
    let path_str = String::from_utf16_lossy(&path_buf[..parts.dwUrlPathLength as usize]);
    let extra_str = String::from_utf16_lossy(&extra_buf[..parts.dwExtraInfoLength as usize]);
    let full_path = format!("{path_str}{extra_str}");
    let port = if parts.nPort == 0 { 443 } else { parts.nPort };

    let host_h = HSTRING::from(host_str.as_str());
    let path_h = HSTRING::from(if full_path.is_empty() {
        "/"
    } else {
        full_path.as_str()
    });

    let session = WinHttpHandle(unsafe {
        WinHttpOpen(
            w!("Vela-Browser"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err("WinHttpOpen failed".to_string());
    }

    // Enforce TLS 1.2+ only.
    let tls_protocols: u32 =
        WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
    unsafe {
        let _ = WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            Some(&tls_protocols.to_ne_bytes()),
        );
    }

    let connect = WinHttpHandle(unsafe { WinHttpConnect(session.0, &host_h, port, 0) });
    if connect.0.is_null() {
        return Err("WinHttpConnect failed".to_string());
    }

    let request = WinHttpHandle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            w!("GET"),
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return Err("WinHttpOpenRequest failed".to_string());
    }

    // Zero cookies / zero tracking state.
    let disable_cookies: u32 = WINHTTP_DISABLE_COOKIES;
    unsafe {
        let _ = WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disable_cookies.to_ne_bytes()),
        );
    }

    let headers_wide: Option<Vec<u16>> = if accept_github_json {
        Some(
            "Accept: application/vnd.github+json\r\n"
                .encode_utf16()
                .collect(),
        )
    } else {
        None
    };

    unsafe {
        WinHttpSendRequest(request.0, headers_wide.as_deref(), None, 0, 0, 0)
            .map_err(|e| format!("WinHttpSendRequest failed: {e}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|e| format!("WinHttpReceiveResponse failed: {e}"))?;
    }

    let mut status_code: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut c_void),
            &mut status_len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("WinHttpQueryHeaders failed: {e}"))?;
    }

    if status_code != 200 {
        return Err(format!("Unexpected HTTP status {status_code} for '{url}'"));
    }

    let mut body = Vec::new();
    let mut chunk = vec![0u8; READ_CHUNK_SIZE];
    loop {
        let mut available: u32 = 0;
        unsafe {
            WinHttpQueryDataAvailable(request.0, &mut available)
                .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
        }
        if available == 0 {
            break;
        }
        let to_read = (available as usize).min(chunk.len());
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut c_void,
                to_read as u32,
                &mut read,
            )
            .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
        }
        if read == 0 {
            break;
        }
        if body.len().saturating_add(read as usize) > MAX_DOWNLOAD_BYTES {
            return Err("Download exceeded 100 MB safety limit".to_string());
        }
        body.extend_from_slice(&chunk[..read as usize]);
    }

    Ok(body)
}

fn select_windows_x64_asset<'a>(
    assets: &'a [GithubAsset],
    version: &str,
) -> Option<&'a GithubAsset> {
    let std_name = format!("Vela_{version}_windows_x64.exe");
    let legacy_name = format!("vela-{version}-windows-x64.exe");
    assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&std_name))
        .or_else(|| {
            assets.iter().find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.ends_with("_windows_x64.exe") && !lower.ends_with("_setup.exe")
            })
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(&legacy_name))
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with("-windows-x64.exe"))
        })
        .or_else(|| {
            assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case("vela.exe"))
        })
}

/// Checks GitHub Releases for a newer SemVer 2.0.0 version of Vela.
pub fn check_for_updates(current_version: &str) -> Result<UpdateCheckOutcome, String> {
    let bytes = http_get_bytes(GITHUB_LATEST_API_URL, true)?;
    let release: GithubRelease = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Failed to parse GitHub release JSON: {e}"))?;

    let latest_ver = parse_semver(&release.tag_name)?.to_string();
    if !is_newer(current_version, &release.tag_name)? {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_version.to_string(),
            latest: latest_ver,
        });
    }

    let asset = select_windows_x64_asset(&release.assets, &latest_ver).ok_or_else(|| {
        format!(
            "Release {} does not contain a Windows x64 executable.",
            release.tag_name
        )
    })?;

    let sha256sums_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    Ok(UpdateCheckOutcome::Available(UpdateInfo {
        version: latest_ver,
        tag: release.tag_name,
        html_url: release.html_url,
        asset_name: asset.name.clone(),
        asset_url: asset.browser_download_url.clone(),
        sha256sums_url,
    }))
}

/// Downloads, strictly verifies via `SHA256SUMS.txt` (fail-closed), hot-swaps
/// the running executable, updates `HKCU` Uninstall `DisplayVersion`, and
/// relaunches the new binary with `--wait-pid <PID>`.
pub fn download_and_apply_update(info: &UpdateInfo) -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to locate current executable: {e}"))?;

    if let Some(reason) = self_update_disabled_reason(&current_exe) {
        return Err(format!("Auto-update is disabled ({reason})."));
    }

    let sums_url = info
        .sha256sums_url
        .as_deref()
        .ok_or_else(|| "Release is missing SHA256SUMS.txt; aborting update.".to_string())?;

    if !is_allowed_download_url(&info.asset_url) {
        return Err(format!(
            "Refusing untrusted download URL: {}",
            info.asset_url
        ));
    }
    if !is_allowed_download_url(sums_url) {
        return Err(format!("Refusing untrusted checksums URL: {sums_url}"));
    }

    let sums_bytes = http_get_bytes(sums_url, false)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|e| format!("SHA256SUMS.txt is not valid UTF-8: {e}"))?;
    let sums = parse_sha256sums(&sums_text);
    let expected_hash = sums.get(&info.asset_name).ok_or_else(|| {
        format!(
            "SHA256SUMS.txt does not contain an entry for '{}'; aborting update.",
            info.asset_name
        )
    })?;

    let bin_bytes = http_get_bytes(&info.asset_url, false)?;
    let staged_new = new_exe_path_for(&current_exe);
    fs::write(&staged_new, &bin_bytes).map_err(|e| {
        format!(
            "Failed to write staged update '{}': {e}",
            staged_new.display()
        )
    })?;

    if !verify_sha256(&bin_bytes, expected_hash) {
        let _ = fs::remove_file(&staged_new);
        return Err("SHA-256 mismatch for downloaded executable; update aborted.".to_string());
    }

    let prev_version = env!("CARGO_PKG_VERSION");
    let pending = pending_marker_path_for(&current_exe);
    fs::write(&pending, format!("{prev_version}\n{}", info.version)).map_err(|e| {
        let _ = fs::remove_file(&staged_new);
        format!("Failed to write update marker '{}': {e}", pending.display())
    })?;

    if let Err(err) = swap_binary_atomic(&current_exe, &staged_new) {
        let _ = fs::remove_file(&pending);
        return Err(err);
    }

    let child = match Command::new(&current_exe)
        .args(["--wait-pid", &std::process::id().to_string()])
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            let _ = rollback_from_backup(&current_exe, prev_version);
            return Err(format!(
                "Failed to launch updated binary '{}' (rolled back): {err}",
                current_exe.display()
            ));
        }
    };

    // Spawn an independent watcher from the known-good old binary so rollback
    // succeeds even if the new binary crashes immediately or this process exits.
    let backup = old_exe_path_for(&current_exe);
    if backup.exists() {
        let _ = Command::new(&backup)
            .args([
                "--watch-update",
                "--child-pid",
                &child.id().to_string(),
                "--target",
                &current_exe.to_string_lossy(),
                "--prev-version",
                prev_version,
            ])
            .spawn();
    }

    update_uninstall_display_version(&info.version);
    Ok(())
}

/// If launched with `--watch-update`, supervises the newly updated process and
/// automatically rolls back to `<app>.old.exe` if it exits or times out before
/// confirming that its main window opened. Returns `true` when the caller should exit.
pub fn handle_watch_update_from_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--watch-update") {
        return false;
    }

    let mut child_pid: Option<u32> = None;
    let mut target: Option<PathBuf> = None;
    let mut prev_version = env!("CARGO_PKG_VERSION").to_string();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--child-pid" if i + 1 < args.len() => {
                child_pid = args[i + 1].parse().ok();
                i += 1;
            }
            "--target" if i + 1 < args.len() => {
                target = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            "--prev-version" if i + 1 < args.len() => {
                prev_version = args[i + 1].clone();
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    if let (Some(pid), Some(target_path)) = (child_pid, target) {
        let confirmed = watch_child_until_confirmed(pid, &target_path, Duration::from_secs(20));
        if !confirmed && rollback_from_backup(&target_path, &prev_version).is_ok() {
            let _ = Command::new(&target_path).spawn();
        }
    }
    true
}

fn watch_child_until_confirmed(child_pid: u32, target: &Path, timeout: Duration) -> bool {
    let pending = pending_marker_path_for(target);
    let start = Instant::now();

    loop {
        if !pending.exists() {
            return true;
        }
        if start.elapsed() >= timeout {
            // Timed out without confirming: terminate the hung child if still alive.
            unsafe {
                if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, child_pid) {
                    let _ = TerminateProcess(handle, 1);
                    let _ = CloseHandle(handle);
                }
            }
            return !pending.exists();
        }

        // Probe whether the child process has already exited.
        let exited = unsafe {
            match OpenProcess(PROCESS_SYNCHRONIZE, false, child_pid) {
                Ok(handle) => {
                    let wait = WaitForSingleObject(handle, 150);
                    let _ = CloseHandle(handle);
                    wait == WAIT_OBJECT_0
                }
                Err(_) => true,
            }
        };

        if exited {
            return !pending.exists();
        }
    }
}

/// Marks the update as confirmed after the main window has successfully opened,
/// and then cleans up backup/staging files (keeping them untouched until confirmed).
pub fn confirm_update_started() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let pending = pending_marker_path_for(&exe);
    if pending.exists() {
        let _ = fs::remove_file(&pending);
    }
    sweep_old_executable();
}

/// Waits for `--wait-pid <PID>` if supplied on the command line (up to 15 s).
pub fn wait_for_parent_pid_from_args() {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i + 1 < args.len() {
        if args[i] == "--wait-pid"
            && let Ok(pid) = args[i + 1].parse::<u32>()
        {
            unsafe {
                if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                    let _ = WaitForSingleObject(handle, 15_000);
                    let _ = CloseHandle(handle);
                }
            }
            break;
        }
        i += 1;
    }
}

/// Removes leftover `<app>.old.exe` / `<app>.new.exe` / `<app>.broken.exe`
/// (and legacy `.exe.old`/`.exe.new`) only when the active executable exists
/// and no unconfirmed update marker is present.
pub fn sweep_old_executable() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !exe.exists() {
        return;
    }
    if pending_marker_path_for(&exe).exists() {
        return;
    }

    let mut legacy_old = exe.as_os_str().to_os_string();
    legacy_old.push(".old");
    let mut legacy_new = exe.as_os_str().to_os_string();
    legacy_new.push(".new");

    for path in [
        old_exe_path_for(&exe),
        new_exe_path_for(&exe),
        broken_exe_path_for(&exe),
        PathBuf::from(legacy_old),
        PathBuf::from(legacy_new),
    ] {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_semver_and_is_newer_handles_prerelease_numeric_ordering() {
        assert!(parse_semver("1.0.0-rc.2").unwrap() < parse_semver("1.0.0-rc.10").unwrap());
        assert!(parse_semver("1.0.0-rc.10").unwrap() < parse_semver("1.0.0").unwrap());
        assert!(is_newer("1.0.0-rc.2", "v1.0.0-rc.10").unwrap());
        assert!(is_newer("1.0.0-rc.10", "1.0.0").unwrap());
        assert!(!is_newer("1.0.0", "1.0.0-rc.10").unwrap());
        assert!(!is_newer("0.1.0", "v0.1.0").unwrap());
        assert!(parse_semver("not-semver").is_err());
    }

    #[test]
    fn parse_sha256sums_handles_standard_binary_and_malformed_lines() {
        let h1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let h2 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let text = format!(
            "# comment\n\n{h1}  vela-0.2.0-windows-x64.exe\n{h2} *Vela-Setup-x64.exe\nbadhash file.exe\n"
        );
        let parsed = parse_sha256sums(&text);
        assert_eq!(
            parsed.get("vela-0.2.0-windows-x64.exe").map(String::as_str),
            Some(h1)
        );
        assert_eq!(
            parsed.get("Vela-Setup-x64.exe").map(String::as_str),
            Some(h2.to_ascii_lowercase().as_str())
        );
        assert!(!parsed.contains_key("file.exe"));
    }

    #[test]
    fn dev_build_path_blocks_target_folders() {
        assert!(is_dev_build_path(Path::new(
            r"C:\repo\vela\target\release-dist\vela.exe"
        )));
        assert!(is_dev_build_path(Path::new(
            "/home/dev/vela/target/debug/vela"
        )));
        assert!(!is_dev_build_path(Path::new(
            r"C:\Users\Pablo\AppData\Local\Vela\vela.exe"
        )));
    }

    #[test]
    fn allowed_url_check_blocks_untrusted_hosts() {
        assert!(is_allowed_download_url(
            "https://github.com/PabloRS98/vela/releases/download/v0.2.0/vela-0.2.0-windows-x64.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://evil.example.com/vela.exe"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/PabloRS98/vela/releases/download/v0.2.0/vela.exe"
        ));
    }

    #[test]
    fn hot_swap_uses_new_exe_and_old_exe_and_rolls_back_on_failure() {
        let dir = std::env::temp_dir().join(format!("vela_hotswap_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("vela.exe");
        let staged = new_exe_path_for(&target);
        let backup = old_exe_path_for(&target);
        assert_eq!(staged.file_name().unwrap(), "vela.new.exe");
        assert_eq!(backup.file_name().unwrap(), "vela.old.exe");

        fs::write(&target, b"v1").unwrap();
        fs::write(&staged, b"v2").unwrap();
        swap_binary_atomic(&target, &staged).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"v2");
        assert_eq!(fs::read(&backup).unwrap(), b"v1");

        // Rollback when staged file is missing.
        let missing = dir.join("missing.new.exe");
        assert!(swap_binary_atomic(&target, &missing).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"v2");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn managed_install_detects_winget_scoop_store_homebrew_flatpak() {
        assert_eq!(
            managed_install_reason(Path::new(
                r"C:\Program Files\WindowsApps\PabloRS98.Vela_0.1.1\vela.exe"
            )),
            Some("Microsoft Store")
        );
        assert_eq!(
            managed_install_reason(Path::new(
                r"C:\Users\pablo\scoop\apps\vela\current\vela.exe"
            )),
            Some("Scoop")
        );
        assert_eq!(
            managed_install_reason(Path::new(
                r"C:\Users\pablo\AppData\Local\Microsoft\WinGet\Packages\PabloRS98.Vela\vela.exe"
            )),
            Some("Winget")
        );
        assert_eq!(
            managed_install_reason(Path::new("/opt/homebrew/Cellar/vela/0.1.1/bin/vela")),
            Some("Homebrew")
        );
        assert_eq!(
            managed_install_reason(Path::new("/app/bin/vela")),
            Some("Flatpak")
        );
        assert_eq!(
            managed_install_reason(Path::new(r"C:\Users\pablo\AppData\Local\Vela\vela.exe")),
            None
        );
    }

    #[test]
    fn select_windows_x64_asset_prefers_standard_naming_and_skips_setup() {
        let standard = vec![
            GithubAsset {
                name: "Vela_0.2.0_windows_x64_setup.exe".into(),
                browser_download_url: "https://example/setup".into(),
            },
            GithubAsset {
                name: "Vela_0.2.0_windows_x64.exe".into(),
                browser_download_url: "https://example/exe".into(),
            },
        ];
        assert_eq!(
            select_windows_x64_asset(&standard, "0.2.0").map(|a| a.name.as_str()),
            Some("Vela_0.2.0_windows_x64.exe")
        );

        let legacy = vec![GithubAsset {
            name: "vela-0.2.0-windows-x64.exe".into(),
            browser_download_url: "https://example/legacy".into(),
        }];
        assert_eq!(
            select_windows_x64_asset(&legacy, "0.2.0").map(|a| a.name.as_str()),
            Some("vela-0.2.0-windows-x64.exe")
        );
    }

    #[test]
    fn rollback_restores_old_exe_and_clears_pending_marker() {
        let dir = std::env::temp_dir().join(format!("vela_rb_backup_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("vela.exe");
        let backup = old_exe_path_for(&target);
        let broken = broken_exe_path_for(&target);
        let pending = pending_marker_path_for(&target);

        fs::write(&target, b"broken-new-binary").unwrap();
        fs::write(&backup, b"working-old-binary").unwrap();
        fs::write(&pending, b"0.1.0\n0.1.1").unwrap();

        // Safety: test must not touch Windows registry.
        unsafe {
            std::env::set_var("VELA_NO_REGISTRY_UPDATE", "1");
        }
        rollback_from_backup(&target, "0.1.0").unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"working-old-binary");
        assert_eq!(fs::read(&broken).unwrap(), b"broken-new-binary");
        assert!(!pending.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_detects_early_exit_without_confirmation() {
        let dir = std::env::temp_dir().join(format!("vela_watch_fail_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("vela.exe");
        let pending = pending_marker_path_for(&target);
        fs::write(&pending, b"0.1.0\n0.1.1").unwrap();

        // Spawn a short-lived process that exits immediately without removing `pending`.
        let mut child = Command::new("cmd.exe")
            .args(["/C", "exit 1"])
            .spawn()
            .unwrap();
        let confirmed = watch_child_until_confirmed(child.id(), &target, Duration::from_secs(5));
        let _ = child.wait();
        assert!(!confirmed);

        // Removing `pending` simulates the new window opening and confirming.
        fs::remove_file(&pending).unwrap();
        assert!(watch_child_until_confirmed(
            child.id(),
            &target,
            Duration::from_secs(1)
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
