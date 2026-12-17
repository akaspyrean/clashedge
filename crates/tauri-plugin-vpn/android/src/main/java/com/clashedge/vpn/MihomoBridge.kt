package com.clashedge.vpn

/**
 * Adapter to the gomobile-generated Mihomo core shared with the Android app
 * (`packaging/android/mihomo-wrapper`).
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

    fun start(config: String, tunFd: Int, homeDir: String): String? {
        val core = coreClass() ?: return "Mihomo core is not bundled in this build"
        return try {
            // gomobile maps Go's int64 to Java long: the AAR exports
            // start(String, long, String). Looking up `int` throws
            // NoSuchMethodException at runtime and the VPN silently fails.
            val method = core.getMethod(
                "start",
                String::class.java,
                Long::class.javaPrimitiveType,
                String::class.java,
            )
            val result = method.invoke(null, config, tunFd.toLong(), homeDir)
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
        }
    }
}
