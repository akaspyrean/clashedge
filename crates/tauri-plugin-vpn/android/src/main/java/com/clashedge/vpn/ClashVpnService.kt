package com.clashedge.vpn

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor

/**
 * Owns the TUN interface and hands its file descriptor to the embedded Mihomo
 * core. All proxy logic stays inside Mihomo; this service only performs the
 * Android platform duties (permission, foreground, fd lifetime).
 */
class ClashVpnService : VpnService() {

    private var tun: ParcelFileDescriptor? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val config = intent?.getStringExtra(EXTRA_CONFIG)
        if (config.isNullOrBlank()) {
            stopSelf()
            return START_NOT_STICKY
        }
        startForeground(NOTIFICATION_ID, buildNotification())

        val descriptor = Builder()
            .setSession("ClashEdge")
            .setMtu(MTU)
            .addAddress("10.10.10.2", 30)
            .addRoute("0.0.0.0", 0)
            .addAddress("fd00::2", 126)
            .addRoute("::", 0)
            .addDnsServer("10.10.10.1")
            .establish()
            ?: return START_NOT_STICKY

        tun = descriptor
        isRunning = true
        // App-private, writable home for the core's geodata/cache.
        val failure = MihomoBridge.start(config, descriptor.fd, filesDir.absolutePath)
        if (failure != null) {
            MihomoBridge.stop()
            descriptor.close()
            tun = null
            isRunning = false
            stopSelf()
        }
        return START_STICKY
    }

    override fun onRevoke() {
        release()
        super.onRevoke()
    }

    override fun onDestroy() {
        release()
        super.onDestroy()
    }

    private fun release() {
        MihomoBridge.stop()
        tun?.close()
        tun = null
        isRunning = false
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
            .setOngoing(true)
            .build()
    }

    companion object {
        const val EXTRA_CONFIG = "config"
        private const val MTU = 1500
        private const val NOTIFICATION_ID = 0x5647
        private const val CHANNEL_ID = "clashedge_vpn"

        /** True while the TUN interface is established. */
        @Volatile
        var isRunning: Boolean = false
            private set
    }
}
