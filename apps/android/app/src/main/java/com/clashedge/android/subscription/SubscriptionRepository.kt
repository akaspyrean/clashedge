package com.clashedge.android.subscription

import android.content.Context
import com.clashedge.android.model.Node
import com.clashedge.android.util.Logger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import java.util.concurrent.TimeUnit

/**
 * Downloads + normalizes a subscription URL into a nodes-only list.
 *
 * Parsing is delegated to [SubscriptionParser], which has no Android or network
 * dependencies and is covered directly by the shared golden fixtures.
 *
 * Platform boundary: "subscription provides nodes, the app owns the policy" - same
 * rule as Windows. Only proxies / proxy-providers are extracted; the subscription
 * never supplies proxy-groups or rules (RuntimeConfigGenerator owns those).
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

    /** Fetch + normalize a subscription URL into [Node]s. */
    suspend fun fetch(url: String): List<Node> = withContext(Dispatchers.IO) {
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
            val body = resp.body?.let { readBounded(it.byteStream(), MAX_BODY_BYTES) }.orEmpty()
            normalize(body)
        }
    }

    /** Normalize a subscription payload (YAML / Base64 / URI list) into [Node]s. */
    fun normalize(body: String): List<Node> = SubscriptionParser.normalize(body)
}
