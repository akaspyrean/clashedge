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

/**
 * Owns the TUN interface and hands its file descriptor to the embedded Mihomo
 * core. All proxy logic stays inside Mihomo; this service only performs the
 * Android platform duties (permission, foreground, fd lifetime, network
 * recovery).
 *
 * The last config is persisted so an OS-initiated restart (START_STICKY after
 * the process was killed) can reconnect instead of silently giving up. A
 * network change re-establishes the tunnel and restarts the core, because the
 * old fd and DNS state are tied to the previous network.
 */
class ClashVpnService : VpnService() {

    private var tun: ParcelFileDescriptor? = null
    private var currentConfig: String? = null
    private var homeDir: String? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var coreStarted = false
    // Android per-app routing. Mutually exclusive in VpnService.Builder.
    private var allowedApps: List<String> = emptyList()
    private var disallowedApps: List<String> = emptyList()

    private val handler = Handler(Looper.getMainLooper())
    private val restartTunnel = Runnable { restartAfterNetworkChange() }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val config = intent?.getStringExtra(EXTRA_CONFIG)?.takeIf { it.isNotBlank() }
            ?: persistedConfig(this)
        if (config.isNullOrBlank()) {
            stopSelf()
            return START_NOT_STICKY
        }
        persistConfig(this, config)
        currentConfig = config
        // The Rust shell passes its data dir so mihomo sees the same geodata and
        // rule files the app manages; a JS-initiated start falls back to filesDir.
        val requestedHome = intent?.getStringExtra(EXTRA_HOME_DIR)?.takeIf { it.isNotBlank() }
        if (requestedHome != null) persistHomeDir(this, requestedHome)
        homeDir = requestedHome ?: persistedHomeDir(this) ?: filesDir.absolutePath
        // The Rust shell always sends both lists (possibly empty), so a null
        // extra only happens on an OS restart: reuse the persisted filters.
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

        // A second start with a new profile must not leave the old core running.
        if (coreStarted) {
            stopCore()
        }
        if (tun == null && !establishTunnel()) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (!startCore(config)) {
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
            // Same interface shape as the previously shipped Android app: the
            // public DNS servers are hijacked by mihomo inside the tunnel.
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
                // Allowing our own package would route ClashEdge's subscription
                // and controller traffic into its own tunnel.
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
        lastError = null
        return true
    }

    private fun stopCore() {
        MihomoBridge.stop()
        coreStarted = false
        isRunning = false
    }

    /**
     * Network identity changed (Wi-Fi <-> mobile, VPN underlying network):
     * rebuild the TUN interface and restart the core so DNS, fake-IP and
     * connections bind to the new network. Debounced; only runs while the
     * service is supposed to be connected.
     */
    private fun restartAfterNetworkChange() {
        val config = currentConfig ?: return
        if (!isRunning) return
        val connectivity = getSystemService(ConnectivityManager::class.java)
        if (connectivity?.activeNetwork == null) {
            // Offline: wait for the next onAvailable instead of tearing down.
            return
        }
        stopCore()
        tun?.close()
        tun = null
        if (!establishTunnel() || !startCore(config)) {
            Log.e(TAG, "Recovery after network change failed")
            release()
            stopSelf()
        }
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
            // Already unregistered by the system.
        }
    }

    override fun onRevoke() {
        // Permission revoked or another VPN took over: do not fight the system.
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
        unregisterNetworkCallback()
        stopCore()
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

        /** True while the TUN interface is established and the core is serving. */
        @Volatile
        var isRunning: Boolean = false

        /** Last core start failure, for diagnostics in the UI. */
        @Volatile
        var lastError: String? = null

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

        fun clearPersistedConfig(context: Context) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().remove(KEY_CONFIG).apply()
        }
    }
}
