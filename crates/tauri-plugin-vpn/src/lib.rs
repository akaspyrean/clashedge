//! VPN bridge plugin: Android `VpnService` / iOS Network Extension.
//!
//! The plugin owns only platform plumbing. Subscription parsing, node
//! management and config generation stay in `clashedge-core`.
//!
//! On Android the commands are forwarded to the Kotlin `VpnPlugin`
//! (`crates/tauri-plugin-vpn/android`), which asks for VPN consent and drives
//! the foreground `VpnService`. Other platforms register the same command
//! surface but report `NotMobile` instead of faking success.

#[cfg(target_os = "android")]
use serde::Deserialize;
use serde::Serialize;
#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("VPN is only available on Android and iOS")]
    NotMobile,
    #[error("VPN plugin error: {0}")]
    Plugin(String),
}

#[cfg(target_os = "android")]
impl From<tauri::plugin::mobile::PluginInvokeError> for Error {
    fn from(error: tauri::plugin::mobile::PluginInvokeError) -> Self {
        Error::Plugin(error.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VpnStatus {
    pub running: bool,
    pub platform: &'static str,
    /// Last platform-reported start failure, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(target_os = "android")]
#[derive(Debug, Clone, Serialize)]
struct StartArgs {
    config: String,
    /// Writable home for mihomo (geodata, cache) and the TUN service.
    /// Empty means "use the Android files dir".
    home: String,
}

/// Empty payload/response for commands that only report success.
#[cfg(target_os = "android")]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Empty {}

#[cfg(target_os = "android")]
#[derive(Debug, Clone, Deserialize)]
struct MobileStatus {
    running: bool,
    #[serde(default)]
    error: Option<String>,
}

/// Start the platform VPN with the given Mihomo runtime config.
///
/// `home_dir` is the writable directory mihomo uses for geodata and cache;
/// pass an empty string to let the platform fall back to its files dir.
pub fn start<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
) -> Result<(), Error> {
    mobile_start(app, config, home_dir)
}

/// Stop the platform VPN.
pub fn stop<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<(), Error> {
    mobile_stop(app)
}

/// Current platform VPN state.
pub fn status<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    mobile_status(app)
}

/// Frontend command surface: runs the VPN with the given Mihomo config.
#[tauri::command]
async fn start_vpn<R: Runtime>(app: tauri::AppHandle<R>, config: String) -> Result<(), String> {
    // The JS surface does not choose a home dir: the platform default is correct
    // for a direct invocation, while the Rust shell passes its data dir.
    start(&app, config, String::new()).map_err(|error| error.to_string())
}

#[tauri::command]
async fn stop_vpn<R: Runtime>(app: tauri::AppHandle<R>) -> Result<(), String> {
    stop(&app).map_err(|error| error.to_string())
}

#[tauri::command]
async fn vpn_status<R: Runtime>(app: tauri::AppHandle<R>) -> Result<VpnStatus, String> {
    status(&app).map_err(|error| error.to_string())
}

#[cfg(target_os = "android")]
struct VpnHandle<R: Runtime>(PluginHandle<R>);

#[cfg(target_os = "android")]
fn mobile_start<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
) -> Result<(), Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    handle.0.run_mobile_plugin::<Empty>(
        "startVpn",
        StartArgs {
            config,
            home: home_dir,
        },
    )?;
    Ok(())
}

#[cfg(target_os = "android")]
fn mobile_stop<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<(), Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    handle.0.run_mobile_plugin::<Empty>("stopVpn", Empty {})?;
    Ok(())
}

#[cfg(target_os = "android")]
fn mobile_status<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    let status: MobileStatus = handle.0.run_mobile_plugin("vpnStatus", Empty {})?;
    Ok(VpnStatus {
        running: status.running,
        platform: "android",
        error: status.error,
    })
}

#[cfg(not(target_os = "android"))]
fn mobile_start<R: Runtime>(
    _app: &tauri::AppHandle<R>,
    _config: String,
    _home_dir: String,
) -> Result<(), Error> {
    Err(Error::NotMobile)
}

#[cfg(not(target_os = "android"))]
fn mobile_stop<R: Runtime>(_app: &tauri::AppHandle<R>) -> Result<(), Error> {
    Err(Error::NotMobile)
}

#[cfg(not(target_os = "android"))]
fn mobile_status<R: Runtime>(_app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    Ok(VpnStatus {
        running: false,
        platform: if cfg!(target_os = "ios") {
            "ios"
        } else {
            "desktop"
        },
        error: None,
    })
}

/// Registers the plugin and, on Android, the Kotlin bridge class.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("vpn")
        .invoke_handler(tauri::generate_handler![start_vpn, stop_vpn, vpn_status])
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = api.register_android_plugin("com.clashedge.vpn", "VpnPlugin")?;
                app.manage(VpnHandle(handle));
            }
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}
