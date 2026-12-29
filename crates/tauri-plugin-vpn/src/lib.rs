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
    /// The core process itself is alive (Mihomo started within the tunnel).
    pub core_running: bool,
    /// The TUN interface is actually up; traffic inside the tunnel may still
    /// be black-holed if the core failed but kill switch is armed.
    pub tunnel_active: bool,
    pub platform: &'static str,
    /// The VPN service is running with kill switch armed (core failure keeps
    /// the tunnel up as a black hole instead of tearing it down).
    pub kill_switch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(mobile)]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct StartArgs {
    config: String,
    home: String,
    #[serde(default)]
    allowed_apps: Vec<String>,
    #[serde(default)]
    disallowed_apps: Vec<String>,
    /// Kill switch is desired: the VPN service must not tear down the tunnel
    /// (leaving traffic unprotected) when the core fails; it keeps the tunnel
    /// as a black hole and reports the error instead.
    #[serde(default)]
    kill_switch: bool,
}

#[cfg(mobile)]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Empty {}

#[cfg(mobile)]
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileStatus {
    running: bool,
    tunnel_active: bool,
    core_running: bool,
    kill_switch: bool,
    error: Option<String>,
}

pub fn start<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
    kill_switch: bool,
) -> Result<(), Error> {
    start_with_apps(app, config, home_dir, Vec::new(), Vec::new(), kill_switch)
}

pub fn start_with_apps<R: Runtime>(
    app: &tauri::AppHandle<R>,
    config: String,
    home_dir: String,
    allowed_apps: Vec<String>,
    disallowed_apps: Vec<String>,
    kill_switch: bool,
) -> Result<(), Error> {
    mobile_start(
        app,
        config,
        home_dir,
        allowed_apps,
        disallowed_apps,
        kill_switch,
    )
}

pub fn stop<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<(), Error> {
    mobile_stop(app)
}

pub fn status<R: Runtime>(app: &tauri::AppHandle<R>) -> Result<VpnStatus, Error> {
    mobile_status(app)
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
    kill_switch: bool,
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
            kill_switch,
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
        core_running: status.core_running,
        tunnel_active: status.tunnel_active,
        platform: if cfg!(target_os = "android") {
            "android"
        } else {
            "ios"
        },
        kill_switch: status.kill_switch,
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
    _kill_switch: bool,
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
        core_running: false,
        tunnel_active: false,
        platform: "desktop",
        kill_switch: false,
        error: None,
    })
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("vpn")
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
