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
}

/**
 * Minimal Tauri plugin surface for the Android VPN.
 *
 * Only platform responsibilities live here: VPN authorization, starting and
 * stopping [ClashVpnService], and reporting its state. Subscription parsing,
 * configuration generation and node management are handled by the Rust core.
 */
@TauriPlugin
class VpnPlugin(private val activity: Activity) : Plugin(activity) {

    private var pendingConfig: String? = null
    private var pendingHomeDir: String? = null

    @Command
    fun startVpn(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        val permissionIntent = VpnService.prepare(activity)
        if (permissionIntent != null) {
            pendingConfig = args.config
            pendingHomeDir = args.home
            startActivityForResult(invoke, permissionIntent, "vpnPermissionResult")
            return
        }
        launchService(args.config, args.home, invoke)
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
        result.put("platform", "android")
        ClashVpnService.lastError?.let { result.put("error", it) }
        invoke.resolve(result)
    }

    private fun launchService(config: String, homeDir: String, invoke: Invoke) {
        val intent = Intent(activity, ClashVpnService::class.java)
            .putExtra(ClashVpnService.EXTRA_CONFIG, config)
            .putExtra(ClashVpnService.EXTRA_HOME_DIR, homeDir)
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
        pendingConfig = null
        pendingHomeDir = null
        if (result.resultCode == Activity.RESULT_OK && config != null) {
            launchService(config, homeDir ?: "", invoke)
        } else {
            invoke.reject("VPN permission denied")
        }
    }
}
