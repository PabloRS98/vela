//! Standalone updater binary (`vela-updater`) using WinHTTP (zero cookies),
//! SHA-256 verification, and crash-safe `rename-self-aside` replacement.

use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Networking::WinHttp::{
    URL_COMPONENTS, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpCrackUrl, WinHttpOpen,
    WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

const LATEST_MANIFEST_URL: &str =
    "https://github.com/PabloRS98/vela/releases/latest/download/latest.json";
const ALLOWED_DOWNLOAD_PREFIXES: &[&str] =
    &["https://github.com/PabloRS98/vela/releases/download/"];
const MAX_DOWNLOAD_BYTES: usize = 100 * 1024 * 1024;
const READ_CHUNK_SIZE: usize = 32 * 1024;

#[derive(Debug, Deserialize, Serialize)]
struct ReleaseManifest {
    version: String,
    tag: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    notes_url: Option<String>,
    windows_x64: WindowsX64Assets,
}

#[derive(Debug, Deserialize, Serialize)]
struct WindowsX64Assets {
    exe_url: String,
    exe_sha256: String,
    #[serde(default)]
    updater_url: Option<String>,
    #[serde(default)]
    updater_sha256: Option<String>,
    #[serde(default)]
    setup_url: Option<String>,
    #[serde(default)]
    setup_sha256: Option<String>,
    #[serde(default)]
    portable_url: Option<String>,
    #[serde(default)]
    portable_sha256: Option<String>,
}

#[derive(Debug, Serialize)]
struct CheckResult {
    update_available: bool,
    current_version: String,
    latest_version: String,
    tag: String,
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

fn is_newer_version(current: &str, latest: &str) -> Result<bool, String> {
    let cur = Version::parse(current.trim().trim_start_matches('v'))
        .map_err(|e| format!("Invalid current version '{current}': {e}"))?;
    let lat = Version::parse(latest.trim().trim_start_matches('v'))
        .map_err(|e| format!("Invalid latest version '{latest}': {e}"))?;
    Ok(lat > cur)
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn verify_sha256(data: &[u8], expected_hex: &str) -> bool {
    let actual = sha256_hex(data);
    actual.eq_ignore_ascii_case(expected_hex.trim())
}

fn is_allowed_download_url(url: &str) -> bool {
    ALLOWED_DOWNLOAD_PREFIXES
        .iter()
        .any(|prefix| url.starts_with(prefix))
}

fn backup_path_for(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

fn staged_path_for(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(".new");
    PathBuf::from(name)
}

fn swap_binary_atomic(target: &Path, staged_new: &Path) -> Result<(), String> {
    let backup = backup_path_for(target);
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }

    fs::rename(target, &backup)
        .map_err(|e| format!("Failed to rename '{}' to backup: {e}", target.display()))?;

    if let Err(err) = fs::rename(staged_new, target) {
        let _ = fs::rename(&backup, target);
        return Err(format!(
            "Failed to move '{}' to '{}' (rolled back): {err}",
            staged_new.display(),
            target.display()
        ));
    }

    Ok(())
}

fn wait_for_pid_exit(pid: u32, timeout_ms: u32) {
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

fn is_managed_install(exe_or_target: &Path) -> bool {
    exe_or_target
        .parent()
        .is_some_and(|dir| dir.join(".managed").exists())
}

fn http_get_bytes(url: &str) -> Result<Vec<u8>, String> {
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

    let host_utf16 = &host_buf[..parts.dwHostNameLength as usize];
    let host_str = String::from_utf16_lossy(host_utf16);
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
            w!("Vela-Updater"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err("WinHttpOpen failed".to_string());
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

    unsafe {
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)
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

fn fetch_manifest() -> Result<ReleaseManifest, String> {
    let bytes = http_get_bytes(LATEST_MANIFEST_URL)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Failed to parse latest.json: {e}"))
}

fn cmd_check(current: &str) -> ExitCode {
    if let Ok(exe) = std::env::current_exe()
        && is_managed_install(&exe)
    {
        let res = CheckResult {
            update_available: false,
            current_version: current.to_string(),
            latest_version: current.to_string(),
            tag: String::new(),
        };
        if let Ok(json) = serde_json::to_string(&res) {
            println!("{json}");
        }
        return ExitCode::from(2);
    }

    let manifest = match fetch_manifest() {
        Ok(m) => m,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    let available = match is_newer_version(current, &manifest.version) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    let res = CheckResult {
        update_available: available,
        current_version: current.to_string(),
        latest_version: manifest.version,
        tag: manifest.tag,
    };
    if let Ok(json) = serde_json::to_string(&res) {
        println!("{json}");
    }

    if available {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn cmd_apply(pid: u32, target: &Path, current: &str) -> ExitCode {
    if is_managed_install(target) {
        return ExitCode::SUCCESS;
    }

    let manifest = match fetch_manifest() {
        Ok(m) => m,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    match is_newer_version(current, &manifest.version) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    }

    let exe_url = &manifest.windows_x64.exe_url;
    if !is_allowed_download_url(exe_url) {
        eprintln!("Refusing untrusted download URL: {exe_url}");
        return ExitCode::from(1);
    }

    let bytes = match http_get_bytes(exe_url) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(1);
        }
    };

    if !verify_sha256(&bytes, &manifest.windows_x64.exe_sha256) {
        eprintln!("SHA-256 verification failed for downloaded binary");
        return ExitCode::from(1);
    }

    let staged = staged_path_for(target);
    if let Err(err) = fs::write(&staged, &bytes) {
        eprintln!("Failed to stage update at '{}': {err}", staged.display());
        return ExitCode::from(1);
    }

    wait_for_pid_exit(pid, 15_000);

    if let Err(err) = swap_binary_atomic(target, &staged) {
        let _ = fs::remove_file(&staged);
        eprintln!("{err}");
        return ExitCode::from(1);
    }

    if let Err(err) = Command::new(target).spawn() {
        eprintln!("Failed to relaunch '{}': {err}", target.display());
        return ExitCode::from(1);
    }

    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let mut mode_check = false;
    let mut mode_apply = false;
    let mut current = env!("CARGO_PKG_VERSION").to_string();
    let mut pid: Option<u32> = None;
    let mut target: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => mode_check = true,
            "--apply" => mode_apply = true,
            "--current" => {
                if i + 1 < args.len() {
                    current = args[i + 1].clone();
                    i += 1;
                }
            }
            "--pid" => {
                if i + 1 < args.len() {
                    pid = args[i + 1].parse().ok();
                    i += 1;
                }
            }
            "--target" if i + 1 < args.len() => {
                target = Some(PathBuf::from(&args[i + 1]));
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    if mode_check {
        return cmd_check(&current);
    }
    if mode_apply {
        let (Some(pid), Some(target)) = (pid, target) else {
            eprintln!("Usage: vela-updater --apply --pid <PID> --target <PATH> [--current <VER>]");
            return ExitCode::from(1);
        };
        return cmd_apply(pid, &target, &current);
    }

    eprintln!("Usage: vela-updater --check [--current <VER>]");
    eprintln!("       vela-updater --apply --pid <PID> --target <PATH> [--current <VER>]");
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.1.0", "0.2.0").unwrap());
        assert!(is_newer_version("v0.1.0", "v0.1.1").unwrap());
        assert!(!is_newer_version("0.2.0", "0.2.0").unwrap());
        assert!(!is_newer_version("0.3.0", "0.2.9").unwrap());
        assert!(is_newer_version("not-a-ver", "0.1.0").is_err());
    }

    #[test]
    fn sha256_verification_accepts_valid_and_rejects_mismatch() {
        let data = b"vela-browser";
        let expected = sha256_hex(data);
        assert!(verify_sha256(data, &expected));
        assert!(verify_sha256(data, &expected.to_uppercase()));
        assert!(!verify_sha256(data, "deadbeef"));
    }

    #[test]
    fn allowed_url_check_blocks_untrusted_hosts() {
        assert!(is_allowed_download_url(
            "https://github.com/PabloRS98/vela/releases/download/v0.2.0/vela.exe"
        ));
        assert!(!is_allowed_download_url(
            "https://evil.example.com/vela.exe"
        ));
        assert!(!is_allowed_download_url(
            "http://github.com/PabloRS98/vela/releases/download/v0.2.0/vela.exe"
        ));
    }

    #[test]
    fn atomic_swap_replaces_and_creates_backup() {
        let dir = std::env::temp_dir().join(format!("vela_upd_swap_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("vela.exe");
        let staged = dir.join("vela.exe.new");
        let backup = backup_path_for(&target);
        fs::write(&target, b"old-binary").unwrap();
        fs::write(&staged, b"new-binary").unwrap();

        swap_binary_atomic(&target, &staged).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new-binary");
        assert_eq!(fs::read(&backup).unwrap(), b"old-binary");
        assert!(!staged.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_swap_rolls_back_when_staged_missing() {
        let dir = std::env::temp_dir().join(format!("vela_upd_rb_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("vela.exe");
        let missing = dir.join("does-not-exist.new");
        fs::write(&target, b"original-binary").unwrap();

        assert!(swap_binary_atomic(&target, &missing).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"original-binary");

        let _ = fs::remove_dir_all(&dir);
    }
}
