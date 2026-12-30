package com.clashedge.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.VpnService
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.util.Log

class ClashVpnService : VpnService() {

    private var tun: ParcelFileDescriptor? = null
    private var currentConfig: String? = null
    private var homeDir: String? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var coreStarted = false
    private var allowedApps: List<String> = emptyList()
    private var disallowedApps: List<String> = emptyList()
    private var killSwitch = false
    private var retryCount = 0

    private val handler = Handler(Looper.getMainLooper())
    private val restartTunnel = Runnable { restartAfterNetworkChange() }
    private val retryStart = Runnable { retryStartCore() }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val config = intent?.getStringExtra(EXTRA_CONFIG)?.takeIf { it.isNotBlank() }
            ?: persistedConfig(this)
        if (config.isNullOrBlank()) {
            stopSelf()
            return START_NOT_STICKY
        }
        persistConfig(this, config)
        currentConfig = config
        val requestedHome = intent?.getStringExtra(EXTRA_HOME_DIR)?.takeIf { it.isNotBlank() }
        if (requestedHome != null) persistHomeDir(this, requestedHome)
        homeDir = requestedHome ?: persistedHomeDir(this) ?: filesDir.absolutePath
        val requestedAllowed = intent?.getStringArrayListExtra(EXTRA_ALLOWED_APPS)
        if (requestedAllowed != null) {
            allowedApps = requestedAllowed
            persistAllowedApps(this, requestedAllowed)
        } else {
            allowedApps = persistedAllowedApps(this)
        }
        val requestedDisallowed = intent?.getStringArrayListExtra(EXTRA_DISALLOWED_APPS)
        if (requestedDisallowed != null) {
            disallowedApps = requestedDisallowed
            persistDisallowedApps(this, requestedDisallowed)
        } else {
            disallowedApps = persistedDisallowedApps(this)
        }
        if (intent?.hasExtra(EXTRA_KILL_SWITCH) == true) {
            killSwitch = intent.getBooleanExtra(EXTRA_KILL_SWITCH, false)
            persistKillSwitch(this, killSwitch)
        } else {
            killSwitch = persistedKillSwitch(this)
        }
        killSwitchArmed = killSwitch
        val notification = buildNotification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }

        // A new start cycle must not inherit a pending retry from a previous
        // failed one.
        handler.removeCallbacks(retryStart)
        retryCount = 0

        // A second start with a new profile must not leave the old core running.
        if (coreStarted) {
            stopCore()
        }
        if (tun == null && !establishTunnel()) {
            // No tunnel exists to protect; report and stop.
            lastError = "Failed to establish the VPN tunnel"
            stopSelf()
            return START_NOT_STICKY
        }
        if (!startCore(config)) {
            if (killSwitch && tun != null) {
                // Kill switch: the tunnel stays up as a black hole so traffic
                // cannot fall back to DIRECT while the core is retried.
                lastError = "Mihomo core failed to start; kill switch keeps the tunnel blocking traffic"
                scheduleKillSwitchRetry()
                return START_STICKY
            }
            stopSelf()
            return START_NOT_STICKY
        }
        registerNetworkCallback()
        return START_STICKY
    }

    private fun establishTunnel(): Boolean {
        val builder = Builder()
            .setSession("ClashEdge")
            .setMtu(MTU)
            .addAddress("172.19.0.1", 24)
            .addRoute("0.0.0.0", 0)
            .addAddress("fd00::1", 64)
            .addRoute("::", 0)
            .addDnsServer("223.5.5.5")
            .addDnsServer("119.29.29.29")

        // Android accepts either an allow list or a deny list, never both.
        // Allow mode excludes ClashEdge itself implicitly (it is not listed),
        // so its subscription/controller traffic stays outside the tunnel and
        // cannot loop. Deny mode must explicitly exempt our own package.
        if (allowedApps.isNotEmpty()) {
            if (disallowedApps.isNotEmpty()) {
                Log.w(TAG, "Both per-app lists set; using the allow list")
            }
            for (pkg in allowedApps) {
                if (pkg == packageName) {
                    Log.w(TAG, "Ignoring the VPN app itself in the allow list: $pkg")
                    continue
                }
                try {
                    builder.addAllowedApplication(pkg)
                } catch (e: PackageManager.NameNotFoundException) {
                    Log.w(TAG, "Allowed app not installed: $pkg", e)
                }
            }
        } else {
            for (pkg in (disallowedApps + packageName).distinct()) {
                try {
                    builder.addDisallowedApplication(pkg)
                } catch (e: PackageManager.NameNotFoundException) {
                    Log.w(TAG, "Disallowed app not installed: $pkg", e)
                }
            }
        }

        val descriptor = builder.establish()
        if (descriptor == null) {
            Log.e(TAG, "VpnService.Builder.establish() returned null")
            return false
        }
        tun = descriptor
        tunnelActive = true
        return true
    }

    private fun startCore(config: String): Boolean {
        val descriptor = tun ?: return false
        val home = homeDir ?: filesDir.absolutePath
        val failure = MihomoBridge.start(config, descriptor.fd, home)
        if (failure != null) {
            Log.e(TAG, "Mihomo failed to start: $failure")
            lastError = failure
            MihomoBridge.stop()
            return false
        }
        coreStarted = true
        isRunning = true
        retryCount = 0
        handler.removeCallbacks(retryStart)
        lastError = null
        return true
    }

    private fun stopCore() {
        MihomoBridge.stop()
        coreStarted = false
        isRunning = false
    }

    private fun restartAfterNetworkChange() {
        val config = currentConfig ?: return
        if (!isRunning) return
        val connectivity = getSystemService(ConnectivityManager::class.java)
        if (connectivity?.activeNetwork == null) {
            return
        }
        stopCore()
        // Kill switch: keep the existing tunnel alive while the replacement is
        // attempted, so a failed re-establish never leaves traffic unprotected.
        val oldTun = tun
        tun = null
        if (!establishTunnel()) {
            if (killSwitch && oldTun != null) {
                tun = oldTun
                lastError = "Failed to re-establish the tunnel after a network change; kill switch keeps blocking traffic"
                scheduleKillSwitchRetry()
                return
            }
            oldTun?.close()
            Log.e(TAG, "Recovery after network change failed")
            release()
            stopSelf()
            return
        }
        oldTun?.close()
        if (!startCore(config)) {
            if (killSwitch) {
                lastError = "Mihomo failed to restart after a network change; kill switch keeps the tunnel blocking traffic"
                scheduleKillSwitchRetry()
                return
            }
            Log.e(TAG, "Recovery after network change failed")
            release()
            stopSelf()
        }
    }

    private fun retryStartCore() {
        val config = currentConfig ?: return
        // A retry is only meaningful while the kill switch holds a tunnel and
        // the core is still down; a later start cycle owns recovery otherwise.
        if (!killSwitch || coreStarted) return
        if (tun == null && !establishTunnel()) {
            scheduleKillSwitchRetry()
            return
        }
        if (startCore(config)) {
            registerNetworkCallback()
        } else {
            scheduleKillSwitchRetry()
        }
    }

    private fun scheduleKillSwitchRetry() {
        if (!killSwitch) return
        retryCount += 1
        if (retryCount > KILL_SWITCH_MAX_RETRIES) {
            // Kill switch must never tear down the tunnel: a failed core keeps
            // the tunnel as a black hole until the user stops the VPN or the
            // system revokes the permission. Only stop retrying; keep state.
            Log.e(TAG, "Kill switch retry budget exhausted; keeping tunnel blocked, no further retries")
            return
        }
        handler.removeCallbacks(retryStart)
        handler.postDelayed(retryStart, KILL_SWITCH_RETRY_MS)
    }

    private fun registerNetworkCallback() {
        if (networkCallback != null) return
        val connectivity = getSystemService(ConnectivityManager::class.java) ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = scheduleRestart()
            override fun onLost(network: Network) = scheduleRestart()
        }
        try {
            connectivity.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        } catch (e: RuntimeException) {
            Log.w(TAG, "Unable to register network callback", e)
        }
    }

    private fun scheduleRestart() {
        handler.removeCallbacks(restartTunnel)
        handler.postDelayed(restartTunnel, NETWORK_SETTLE_MS)
    }

    private fun unregisterNetworkCallback() {
        handler.removeCallbacks(restartTunnel)
        val callback = networkCallback ?: return
        networkCallback = null
        try {
            getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(callback)
        } catch (ignored: RuntimeException) {
        }
    }

    override fun onRevoke() {
        clearPersistedConfig(this)
        release()
        stopSelf()
        super.onRevoke()
    }

    override fun onDestroy() {
        release()
        super.onDestroy()
    }

    private fun release() {
        handler.removeCallbacks(retryStart)
        retryCount = 0
        unregisterNetworkCallback()
        stopCore()
        killSwitchArmed = false
        tunnelActive = false
        tun?.close()
        tun = null
        currentConfig = null
    }

    private fun buildNotification(): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, "ClashEdge VPN", NotificationManager.IMPORTANCE_LOW)
            )
        }
        return Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("ClashEdge")
            .setContentText("VPN is running")
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setColor(getColor(R.color.ce_brand_accent))
            .setOngoing(true)
            .build()
    }

    companion object {
        const val EXTRA_CONFIG = "config"
        const val EXTRA_HOME_DIR = "homeDir"
        const val EXTRA_ALLOWED_APPS = "allowedApps"
        const val EXTRA_DISALLOWED_APPS = "disallowedApps"
        private const val TAG = "ClashVpnService"
        private const val MTU = 1400
        private const val NOTIFICATION_ID = 0x5647
        private const val CHANNEL_ID = "clashedge_vpn"
        private const val PREFS = "clashedge_vpn"
        private const val KEY_CONFIG = "config"
        private const val KEY_HOME_DIR = "homeDir"
        private const val KEY_ALLOWED_APPS = "allowedApps"
        private const val KEY_DISALLOWED_APPS = "disallowedApps"
        private const val NETWORK_SETTLE_MS = 3_000L

        @Volatile
        var isRunning: Boolean = false

        @Volatile
        var lastError: String? = null

        @Volatile
        var killSwitchArmed: Boolean = false

        @Volatile
        var tunnelActive: Boolean = false

        const val EXTRA_KILL_SWITCH = "killSwitch"
        private const val KEY_KILL_SWITCH = "killSwitch"
        private const val KILL_SWITCH_MAX_RETRIES = 20
        private const val KILL_SWITCH_RETRY_MS = 2_000L

        fun persistedConfig(context: Context): String? =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getString(KEY_CONFIG, null)

        fun persistConfig(context: Context, config: String) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putString(KEY_CONFIG, config).apply()
        }

        fun persistedHomeDir(context: Context): String? =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getString(KEY_HOME_DIR, null)

        fun persistHomeDir(context: Context, homeDir: String) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putString(KEY_HOME_DIR, homeDir).apply()
        }

        fun persistedAllowedApps(context: Context): List<String> =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getStringSet(KEY_ALLOWED_APPS, emptySet())?.toList() ?: emptyList()

        fun persistAllowedApps(context: Context, packages: List<String>) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putStringSet(KEY_ALLOWED_APPS, packages.toSet()).apply()
        }

        fun persistedDisallowedApps(context: Context): List<String> =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getStringSet(KEY_DISALLOWED_APPS, emptySet())?.toList() ?: emptyList()

        fun persistDisallowedApps(context: Context, packages: List<String>) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putStringSet(KEY_DISALLOWED_APPS, packages.toSet()).apply()
        }

        fun persistedKillSwitch(context: Context): Boolean =
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getBoolean(KEY_KILL_SWITCH, false)

        fun persistKillSwitch(context: Context, killSwitch: Boolean) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putBoolean(KEY_KILL_SWITCH, killSwitch).apply()
        }

        fun clearPersistedConfig(context: Context) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().remove(KEY_CONFIG).apply()
        }
    }
}
