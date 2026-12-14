package com.clashedge.android.subscription

import android.content.Context
import com.clashedge.android.core.NativeCore
import com.clashedge.android.util.Logger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * Downloads a subscription URL and hands the raw payload to the shared Rust core.
 *
 * Parsing is NOT a Kotlin responsibility anymore: [NativeCore.parse] runs the
 * same `clashedge-core` pipeline as the Windows shell (YAML / Base64 / share
 * links, inline providers, normalization). The raw body is what gets persisted,
 * so a future core update re-interprets existing profiles without a migration.
 *
 * Platform boundary: "subscription provides nodes, the app owns the policy" - same
 * rule as Windows. Only proxies / proxy-providers are extracted; the subscription
 * never supplies proxy-groups or rules (`build_runtime_config` owns those).
 */
class SubscriptionRepository(
    private val context: Context,
) {

    private val client = OkHttpClient.Builder()
        .connectTimeout(30, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .build()

    private companion object {
        /** Same 10 MB cap as the Windows client. */
        const val MAX_BODY_BYTES = 10 * 1024 * 1024
    }

    private fun readBounded(input: java.io.InputStream, max: Int): String {
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        input.use { s ->
            while (true) {
                val n = s.read(buf)
                if (n < 0) break
                if (out.size() + n > max) {
                    throw IllegalStateException("subscription exceeds " + max + " bytes")
                }
                out.write(buf, 0, n)
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    /** Fetch a subscription URL and return the raw payload for native parsing. */
    suspend fun fetch(url: String): String = withContext(Dispatchers.IO) {
        Logger.info("fetching subscription")
        val request = Request.Builder().url(url).build()
        client.newCall(request).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IllegalStateException("HTTP " + resp.code + " for subscription")
            }
            SubscriptionHealthNotifications.notifyIfNeeded(
                context,
                url.hashCode().toUInt().toString(),
                resp.header("subscription-userinfo"),
            )
            // Bounded read: a hostile server must not be able to stream unbounded data into memory.
            resp.body?.let { readBounded(it.byteStream(), MAX_BODY_BYTES) }.orEmpty()
        }
    }
}
