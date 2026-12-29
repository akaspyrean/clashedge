package com.clashedge.vpn

import android.app.Activity
import android.content.Intent
import android.net.VpnService
import android.os.Build
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class StartArgs {
    lateinit var config: String
    lateinit var home: String
    var allowedApps: List<String> = emptyList()
    var disallowedApps: List<String> = emptyList()
    var killSwitch: Boolean = false
}

@TauriPlugin
class VpnPlugin(private val activity: Activity) : Plugin(activity) {

    private var pendingConfig: String? = null
    private var pendingHomeDir: String? = null
    private var pendingAllowedApps: List<String> = emptyList()
    private var pendingDisallowedApps: List<String> = emptyList()
    private var pendingKillSwitch: Boolean = false

    @Command
    fun startVpn(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        val permissionIntent = VpnService.prepare(activity)
        if (permissionIntent != null) {
            pendingConfig = args.config
            pendingHomeDir = args.home
            pendingAllowedApps = args.allowedApps
            pendingDisallowedApps = args.disallowedApps
            pendingKillSwitch = args.killSwitch
            startActivityForResult(invoke, permissionIntent, "vpnPermissionResult")
            return
        }
        launchService(args.config, args.home, args.allowedApps, args.disallowedApps, args.killSwitch, invoke)
    }

    @Command
    fun stopVpn(invoke: Invoke) {
        val context = activity.applicationContext
        // Clear the persisted config first: a START_STICKY restart after an
        // explicit stop must not silently reconnect the VPN.
        ClashVpnService.clearPersistedConfig(context)
        context.stopService(Intent(context, ClashVpnService::class.java))
        invoke.resolve(JSObject())
    }

    @Command
    fun vpnStatus(invoke: Invoke) {
        val result = JSObject()
        result.put("running", ClashVpnService.isRunning)
        result.put("coreRunning", ClashVpnService.isRunning)
        result.put("tunnelActive", ClashVpnService.tunnelActive)
        result.put("platform", "android")
        result.put("killSwitch", ClashVpnService.killSwitchArmed)
        ClashVpnService.lastError?.let { result.put("error", it) }
        invoke.resolve(result)
    }

    private fun launchService(
        config: String,
        homeDir: String,
        allowedApps: List<String>,
        disallowedApps: List<String>,
        killSwitch: Boolean,
        invoke: Invoke,
    ) {
        val intent = Intent(activity, ClashVpnService::class.java)
            .putExtra(ClashVpnService.EXTRA_CONFIG, config)
            .putExtra(ClashVpnService.EXTRA_HOME_DIR, homeDir)
            .putExtra(ClashVpnService.EXTRA_KILL_SWITCH, killSwitch)
            .putStringArrayListExtra(ClashVpnService.EXTRA_ALLOWED_APPS, ArrayList(allowedApps))
            .putStringArrayListExtra(ClashVpnService.EXTRA_DISALLOWED_APPS, ArrayList(disallowedApps))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            activity.startForegroundService(intent)
        } else {
            activity.startService(intent)
        }
        invoke.resolve(JSObject())
    }

    @ActivityCallback
    fun vpnPermissionResult(invoke: Invoke, result: ActivityResult) {
        val config = pendingConfig
        val homeDir = pendingHomeDir
        val allowedApps = pendingAllowedApps
        val disallowedApps = pendingDisallowedApps
        val killSwitch = pendingKillSwitch
        pendingConfig = null
        pendingHomeDir = null
        pendingAllowedApps = emptyList()
        pendingDisallowedApps = emptyList()
        pendingKillSwitch = false
        if (result.resultCode == Activity.RESULT_OK && config != null) {
            launchService(config, homeDir ?: "", allowedApps, disallowedApps, killSwitch, invoke)
        } else {
            invoke.reject("VPN permission denied")
        }
    }
}
