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

use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::CloseHandle;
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
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

pub const GITHUB_LATEST_API_URL: &str =
    "https://api.github.com/repos/PabloRS98/vela/releases/latest";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/PabloRS98/vela/releases/latest";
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

/// Detects externally managed installations via a `.managed` marker file.
pub fn is_managed_install(exe_path: &Path) -> bool {
    exe_path
        .parent()
        .is_some_and(|dir| dir.join(".managed").exists())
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

    let preferred_name = format!("vela-{latest_ver}-windows-x64.exe");
    let asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(&preferred_name))
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with("-windows-x64.exe"))
        })
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case("vela.exe"))
        })
        .ok_or_else(|| {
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

    if is_dev_build_path(&current_exe) {
        return Err(
            "Auto-update is disabled when running from a development build directory (\\target\\)."
                .to_string(),
        );
    }
    if is_managed_install(&current_exe) {
        return Err("Updates are managed externally.".to_string());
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

    swap_binary_atomic(&current_exe, &staged_new)?;
    update_uninstall_display_version(&info.version);

    Command::new(&current_exe)
        .args(["--wait-pid", &std::process::id().to_string()])
        .spawn()
        .map_err(|e| format!("Failed to relaunch '{}': {e}", current_exe.display()))?;

    Ok(())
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

/// Removes leftover `<app>.old.exe` / `<app>.new.exe` (and legacy `.exe.old`/`.exe.new`)
/// only when the active executable exists.
pub fn sweep_old_executable() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !exe.exists() {
        return;
    }

    let mut legacy_old = exe.as_os_str().to_os_string();
    legacy_old.push(".old");
    let mut legacy_new = exe.as_os_str().to_os_string();
    legacy_new.push(".new");

    for path in [
        old_exe_path_for(&exe),
        new_exe_path_for(&exe),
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
}
