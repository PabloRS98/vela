#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Main entrypoint for the `vela` desktop browser executable.

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

fn main() {
    if updater::handle_watch_update_from_args() {
        return;
    }
    updater::wait_for_parent_pid_from_args();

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
