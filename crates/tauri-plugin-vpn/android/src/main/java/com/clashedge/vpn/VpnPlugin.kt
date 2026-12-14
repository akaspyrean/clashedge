package com.clashedge.vpn

import android.app.Activity
import android.content.Intent
import android.net.VpnService
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class StartArgs {
    lateinit var config: String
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

    private var pendingStart: Invoke? = null
    private var pendingConfig: String? = null

    @Command
    fun startVpn(invoke: Invoke) {
        val args = invoke.parseArgs(StartArgs::class.java)
        val permissionIntent = VpnService.prepare(activity)
        if (permissionIntent != null) {
            pendingStart = invoke
            pendingConfig = args.config
            activity.startActivityForResult(permissionIntent, VPN_REQUEST_CODE)
            return
        }
        launchService(args.config, invoke)
    }

    @Command
    fun stopVpn(invoke: Invoke) {
        val context = activity.applicationContext
        context.stopService(Intent(context, ClashVpnService::class.java))
        invoke.resolve(JSObject())
    }

    @Command
    fun vpnStatus(invoke: Invoke) {
        val result = JSObject()
        result.put("running", ClashVpnService.isRunning)
        result.put("platform", "android")
        invoke.resolve(result)
    }

    private fun launchService(config: String, invoke: Invoke) {
        val intent = Intent(activity, ClashVpnService::class.java)
            .putExtra(ClashVpnService.EXTRA_CONFIG, config)
        activity.startService(intent)
        invoke.resolve(JSObject())
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != VPN_REQUEST_CODE) return false
        val invoke = pendingStart
        val config = pendingConfig
        pendingStart = null
        pendingConfig = null
        if (resultCode == Activity.RESULT_OK && invoke != null && config != null) {
            launchService(config, invoke)
        } else {
            invoke?.reject("VPN permission denied")
        }
        return true
    }

    companion object {
        private const val VPN_REQUEST_CODE = 0x5647
    }
}
