package com.clashedge.vpn

/**
 * Adapter to the gomobile-generated Mihomo core shared with the Android app
 * (`apps/android/mihomo-wrapper`).
 *
 * The core classes are only present when the Mihomo AAR is bundled. When they
 * are absent the bridge reports it explicitly instead of pretending the VPN is
 * connected.
 */
internal object MihomoBridge {

    private const val CORE_CLASS = "mihomo.Mihomo"

    private fun coreClass(): Class<*>? =
        try {
            Class.forName(CORE_CLASS)
        } catch (_: ClassNotFoundException) {
            null
        }

    /** Returns null on success, otherwise an error message. */
    fun start(config: String, tunFd: Int): String? {
        val core = coreClass() ?: return "Mihomo core is not bundled in this build"
        return try {
            val method = core.getMethod(
                "start",
                String::class.java,
                Int::class.javaPrimitiveType,
                String::class.java,
            )
            val result = method.invoke(null, config, tunFd, "")
            if (result is String && result.isNotBlank()) result else null
        } catch (e: Throwable) {
            e.message ?: e.toString()
        }
    }

    fun stop() {
        val core = coreClass() ?: return
        try {
            core.getMethod("stop").invoke(null)
        } catch (_: Throwable) {
            // Nothing to tear down if the core never started.
        }
    }
}
