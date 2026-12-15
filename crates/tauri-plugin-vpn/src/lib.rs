//! VPN bridge plugin: Android `VpnService` / iOS Network Extension.
//!
//! The plugin owns only platform plumbing. Subscription parsing, node
//! management and config generation stay in `clashedge-core`.
//!
//! On Android the commands are forwarded to the Kotlin `VpnPlugin`
//! (`crates/tauri-plugin-vpn/android`), which asks for VPN consent and drives
//! the foreground `VpnService`. On iOS they are forwarded to the Swift
//! `VpnPlugin` (`crates/tauri-plugin-vpn/ios`), which manages the
//! `NETunnelProviderManager` and starts the PacketTunnel extension. Other
//! platforms register the same command surface but report `NotMobile` instead
//! of faking success.

#[cfg(mobile)]
use serde::Deserialize;
use serde::Serialize;
#[cfg(mobile)]
use tauri::plugin::PluginHandle;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_vpn);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("VPN is only available on Android and iOS")]
    NotMobile,
    #[error("VPN plugin error: {0}")]
    Plugin(String),
}

#[cfg(mobile)]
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

#[cfg(mobile)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartArgs {
    config: String,
    /// Writable home for mihomo (geodata, cache) and the tunnel service.
    /// Empty means "use the platform files dir".
    home: String,
    /// Android per-app routing. Empty lists keep the default (all apps).
    /// iOS ignores them: the Network Extension has no per-app API.
    #[serde(default)]
    allowed_apps: Vec<String>,
    #[serde(default)]
    disallowed_apps: Vec<String>,
}

/// Empty payload/response for commands that only report success.
#[cfg(mobile)]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Empty {}

#[cfg(mobile)]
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
    start_with_apps(app, config, home_dir, Vec::new(), Vec::new())
}

/// Start the platform VPN with Android per-app routing.
///
/// `allowed_apps` / `disallowed_apps` are Android `VpnService.Builder` filters;
/// at most one list is used (allowed wins when both are non-empty) and both are
/// empty by default. Other platforms ignore them.
pub fn start_with_apps<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
    allowed_apps: Vec<String>,
    disallowed_apps: Vec<String>,
) -> Result<(), Error> {
    mobile_start(app, config, home_dir, allowed_apps, disallowed_apps)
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

#[cfg(mobile)]
struct VpnHandle<R: Runtime>(PluginHandle<R>);

#[cfg(mobile)]
fn mobile_start<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
    allowed_apps: Vec<String>,
    disallowed_apps: Vec<String>,
) -> Result<(), Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    handle.0.run_mobile_plugin::<Empty>(
        "startVpn",
        StartArgs {
            config,
            home: home_dir,
            allowed_apps,
            disallowed_apps,
        },
    )?;
    Ok(())
}

#[cfg(mobile)]
fn mobile_stop<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<(), Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    handle.0.run_mobile_plugin::<Empty>("stopVpn", Empty {})?;
    Ok(())
}

#[cfg(mobile)]
fn mobile_status<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    use tauri::Manager;
    let handle = app.state::<VpnHandle<R>>();
    let status: MobileStatus = handle.0.run_mobile_plugin("vpnStatus", Empty {})?;
    Ok(VpnStatus {
        running: status.running,
        platform: if cfg!(target_os = "android") {
            "android"
        } else {
            "ios"
        },
        error: status.error,
    })
}

#[cfg(not(mobile))]
fn mobile_start<R: Runtime>(
    _app: &tauri::AppHandle<R>,
    _config: String,
    _home_dir: String,
    _allowed_apps: Vec<String>,
    _disallowed_apps: Vec<String>,
) -> Result<(), Error> {
    Err(Error::NotMobile)
}

#[cfg(not(mobile))]
fn mobile_stop<R: Runtime>(_app: &tauri::AppHandle<R>) -> Result<(), Error> {
    Err(Error::NotMobile)
}

#[cfg(not(mobile))]
fn mobile_status<R: Runtime>(_app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    Ok(VpnStatus {
        running: false,
        platform: "desktop",
        error: None,
    })
}

/// Registers the plugin and the platform bridge class.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("vpn")
        .invoke_handler(tauri::generate_handler![start_vpn, stop_vpn, vpn_status])
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                use tauri::Manager;
                #[cfg(target_os = "android")]
                let handle = api.register_android_plugin("com.clashedge.vpn", "VpnPlugin")?;
                #[cfg(target_os = "ios")]
                let handle = api.register_ios_plugin(init_plugin_vpn)?;
                app.manage(VpnHandle(handle));
            }
            #[cfg(not(mobile))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}
