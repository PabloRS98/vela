//! Main entrypoint for the `vela` desktop browser executable.

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

/// Removes leftover `.old`/`.new` update files only when the active binary exists.
fn sweep_old_update_files() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !exe.exists() {
        return;
    }
    let mut old_path = exe.as_os_str().to_os_string();
    old_path.push(".old");
    let old = std::path::PathBuf::from(old_path);
    if old.exists() {
        let _ = std::fs::remove_file(old);
    }
    let mut new_path = exe.as_os_str().to_os_string();
    new_path.push(".new");
    let new = std::path::PathBuf::from(new_path);
    if new.exists() {
        let _ = std::fs::remove_file(new);
    }
}

fn main() {
    sweep_old_update_files();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    platform_win::init_dpi_awareness();

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    if let Err(err) = ui_win32::run_window() {
        tracing::error!("Vela exited with error: {err}");
    }

    unsafe {
        CoUninitialize();
    }
}
