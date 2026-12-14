//! ClashEdge portable launcher.
//!
//! The launcher owns the portable package boundary only: data directory
//! seeding, the Data junction, the package mutex, applying signed updates and
//! starting the inner Tauri application. Business logic stays in `clashedge-core`
//! and the shared UI.
//!
//! Arguments (compatible with the historical launcher):
//! - `--clash-edge-autostart`: silent start (no message boxes)
//! - `--wait-pid <pid>`: wait for an old app process before swapping files
//! - `--test-recovery`: fault-injection checks for the update transaction
//! - everything else is forwarded to the inner application.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod data;
mod hash;
#[cfg(windows)]
mod junction;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod recovery_tests;
#[cfg(windows)]
mod update;

fn main() {
    #[cfg(windows)]
    {
        std::process::exit(windows_main());
    }
    #[cfg(not(windows))]
    {
        eprintln!("ClashEdge launcher is Windows-only.");
        std::process::exit(2);
    }
}

#[cfg(windows)]
fn windows_main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--test-recovery") {
        return recovery_tests::run_all();
    }

    let silent = args.iter().any(|arg| arg == "--clash-edge-autostart");
    let mut wait_pid: u32 = 0;
    let mut passthrough: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--wait-pid" && index + 1 < args.len() {
            wait_pid = args[index + 1].parse().unwrap_or(0);
            index += 2;
            continue;
        }
        passthrough.push(args[index].clone());
        index += 1;
    }
    if wait_pid > 0 {
        // In-app "restart and install": the old process must be gone before the
        // update swaps App/.
        platform::wait_for_pid(wait_pid, 30_000);
    }

    let root = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|parent| parent.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));

    match run(&root, &passthrough, silent) {
        Ok(()) => 0,
        Err(error) => {
            if silent {
                update::log_launcher_error(&root, &format!("{error:#}"));
            } else {
                platform::message_box(&format!("{error:#}"), "ClashEdge", false);
            }
            1
        }
    }
}

#[cfg(windows)]
fn run(root: &std::path::Path, passthrough: &[String], silent: bool) -> anyhow::Result<()> {
    use anyhow::{bail, Context};

    let app_dir = root.join("App").join("ClashEdge");
    let executable = app_dir.join("ClashEdge.exe");
    let data = root.join("Data");
    let default_data = root.join("App").join("DefaultData");

    {
        // One launcher per package root may recover / sync / swap at a time.
        // Two instances (double click, autostart + manual) would corrupt App/
        // and the staging area. Released before starting the inner app, which
        // has its own single-instance protection.
        let gate = platform::acquire_launcher_gate(root, 60_000);
        if !gate.held() {
            // Another launcher is stuck: degrade to the old behaviour instead of
            // blocking the user forever.
            update::log_launcher_error(root, "launcher gate timeout; continuing without it");
        }

        update::recover_interrupted_update(root, silent);

        if !executable.is_file() {
            bail!(
                "找不到 ClashEdge 主程序。请完整解压后再启动。\n{}",
                executable.display()
            );
        }

        data::copy_missing(&default_data, &data)?;
        std::fs::create_dir_all(&data)?;
        if let Err(error) = data::sync_default_data(&default_data, &data) {
            update::log_launcher_error(root, &format!("default data sync failed: {error:#}"));
        }
        junction::ensure_data_junction(&app_dir.join("data"), &data)?;

        if !platform::is_inner_app_running(&executable) {
            update::apply_pending_update(root, silent);
        }
    }

    let home = data.join("Home");
    let session = data.join("SessionData");
    let appdata = data.join("AppData");
    let localappdata = data.join("LocalAppData");
    for directory in [&home, &session, &appdata, &localappdata] {
        std::fs::create_dir_all(directory)?;
    }

    let mut command = std::process::Command::new(&executable);
    command.arg(format!("--user-data-dir={}", session.display()));
    command.args(passthrough);
    command.current_dir(&app_dir);
    command
        .env("CLASH_EDGE_DATA_DIR", &data)
        .env("HOME", &home)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &localappdata)
        .stdin(std::process::Stdio::null());
    command.spawn().context("主程序未能启动。")?;
    Ok(())
}
