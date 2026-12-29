//! Thin CLI wrapper around the `updater` library (`vela-updater`).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let mut current = env!("CARGO_PKG_VERSION").to_string();
    let mut mode_check = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--check" => mode_check = true,
            "--current" if i + 1 < args.len() => {
                current = args[i + 1].clone();
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    if !mode_check {
        eprintln!("Usage: vela-updater --check [--current <VER>]");
        return ExitCode::from(1);
    }

    match updater::check_for_updates(&current) {
        Ok(updater::UpdateCheckOutcome::Available(info)) => {
            println!("Update available: v{} ({})", info.version, info.asset_url);
            ExitCode::SUCCESS
        }
        Ok(updater::UpdateCheckOutcome::UpToDate { latest, .. }) => {
            println!("Up to date (v{latest})");
            ExitCode::from(2)
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(1)
        }
    }
}
