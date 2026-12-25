use log::LevelFilter;
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};

pub fn init() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    let mut targets = vec![
        Target::new(TargetKind::Stdout),
        Target::new(TargetKind::Webview),
    ];

    let mut pushed_data_logs = false;
    if crate::util::paths::is_portable_mode() {
        if let Some(root) = crate::util::paths::portable_root() {
            let log_dir = root.join("Data").join("logs");
            if std::fs::create_dir_all(&log_dir).is_ok() {
                targets.push(Target::new(TargetKind::Folder {
                    path: log_dir,
                    file_name: None,
                }));
                pushed_data_logs = true;
            }
        }
    }
    if !pushed_data_logs {
        targets.push(Target::new(TargetKind::LogDir { file_name: None }));
    }

    let app_level = match std::env::var("CLASH_EDGE_LOG")
        .map(|v| v.to_ascii_lowercase())
        .as_deref()
    {
        Ok("trace") => LevelFilter::Trace,
        Ok("debug") => LevelFilter::Debug,
        _ if cfg!(debug_assertions) => LevelFilter::Debug,
        _ => LevelFilter::Info,
    };

    tauri_plugin_log::Builder::new()
        .targets(targets)
        .max_file_size(2 * 1024 * 1024)
        .rotation_strategy(RotationStrategy::KeepSome(5))
        .level_for("clash_edge", app_level)
        .level(LevelFilter::Info)
        .build()
}
