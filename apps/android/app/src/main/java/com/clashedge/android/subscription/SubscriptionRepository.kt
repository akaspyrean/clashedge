package com.clashedge.android.subscription

import android.content.Context
import com.clashedge.android.config.AppConfigStore
import com.clashedge.android.model.Node
import com.clashedge.android.util.Logger
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import org.yaml.snakeyaml.Yaml
import java.net.URLDecoder
import java.net.URI
import java.util.Base64
import java.util.concurrent.TimeUnit
import kotlin.collections.mutableListOf
import kotlin.collections.mutableMapOf
import kotlin.text.Charsets

/**
 * Downloads + normalizes a subscription URL into a nodes-only list.
 *
 * Supported formats:
 *  1. Plain YAML with `proxies:` (Clash style)
 *  2. YAML with `proxy-providers:` inline
 *  3. Base64-encoded URI list (each line a share link)
 *  4. Plain text URI list (each line a share link)
 *
 * Platform boundary: "subscription provides nodes, the app owns the policy" — same
 * rule as Windows. Only `proxies`/`proxy-providers` are extracted; the subscription
 * never supplies proxy-groups/rules (the app always applies the built-in group
 * skeleton from RuntimeConfigGenerator).
 */
class SubscriptionRepository(
    private val context: Context,
    private val appConfig: AppConfigStore,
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
                    throw IllegalStateException("subscription exceeds $max bytes")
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
                throw IllegalStateException("HTTP ${resp.code} for subscription")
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

    /**
     * Normalize a subscription payload (YAML / Base64 / URI list) into [Node]s.
     * Dispatches based on content heuristic.
     */
    fun normalize(body: String): List<Node> = when {
        looksLikeBase64(body) -> parseBase64(body)
        looksLikeUriList(body) -> parseUriList(body)
        else -> parseYaml(body)
    }

    /** Heuristic: non-empty, mostly Base64 chars, few newlines, no YAML keys. */
    private fun looksLikeBase64(s: String): Boolean {
        val t = s.trim()
        if (t.isEmpty()) return false
        if (t.contains("
") && t.lines().size > 5) return false // likely URI list
        // Base64 alphabet check (loose)
        return Regex("^[A-Za-z0-9+/=\\s]+$").matches(t) && t.length >= 20
    }

    /** Heuristic: contains share-link schemes (ss://, vmess://, etc.). */
    private fun looksLikeUriList(s: String): Boolean {
        val t = s.trim()
        val schemeRegex = Regex("(?i)^(ss|vmess|vless|trojan|hysteria2|tuic)://")
        return schemeRegex.matches(t) ||
               t.lines().any { schemeRegex.matches(it.trim()) }
    }

    /** Parse Base64 blob -> decode -> parse as URI list. */
    private fun parseBase64(b64: String): List<Node> {
        val decoded = try {
            String(Base64.getDecoder().decode(b64.trim()), Charsets.UTF_8)
        } catch (e: Exception) {
            throw IllegalStateException("Base64 decode failed: ${e.message}")
        }
        return parseUriList(decoded)
    }

    /** Parse URI list (one share link per line). */
    private fun parseUriList(text: String): List<Node> {
        val nodes = mutableListOf<Node>()
        for (line in text.lineSequence()) {
            val uri = line.trim()
            if (uri.isEmpty() || uri.startsWith("#")) continue
            val node = parseShareLink(uri)
            if (node != null) nodes.add(node)
        }
        return deduplicate(nodes)
    }

    /** Parse a single share link URI into [Node] or null if unsupported. */
    private fun parseShareLink(raw: String): Node? {
        val uri = try { URI(raw) } catch (e: Exception) { return null }
        val scheme = uri.scheme?.lowercase() ?: return null
        val name = try { URLDecoder.decode(uri.fragment ?: "", "UTF-8") } catch (e: Exception) { uri.fragment ?: "node" }

        return when (scheme) {
            "ss" -> parseShadowsocks(uri, name)
            "vmess" -> parseVmess(uri, name)
            "vless" -> parseVless(uri, name)
            "trojan" -> parseTrojan(uri, name)
            "hysteria2" -> parseHysteria2(uri, name)
            "tuic" -> parseTuic(uri, name)
            else -> null
        }
    }

    /** Parse YAML (proxies: / proxy-providers:). */
    private fun parseYaml(text: String): List<Node> {
        val yaml = Yaml()
        val data = try {
            yaml.load(text) as? Map<*, *> ?: return emptyList()
        } catch (e: Exception) {
            throw IllegalStateException("YAML parse failed: ${e.message}")
        }

        val nodes = mutableListOf<Node>()

        // proxies:
        (data["proxies"] as? List<*>)?.forEach { item ->
            (item as? Map<*, *>)?.let { parseProxyNode(it)?.let { nodes.add(it) } }
        }

        // proxy-providers:
        (data["proxy-providers"] as? Map<*, *>)?.forEach { (_, provider) ->
            (provider as? Map<*, *>)?.let { prov ->
                if (prov["type"] == "inline") {
                    val providerName = prov["name"] as? String ?: "provider"
                    (prov["proxies"] as? List<*>)?.forEach { item ->
                        (item as? Map<*, *>)?.let { parseProxyNode(it, providerName)?.let { nodes.add(it) } }
                    }
                }
            }
        }

        return deduplicate(nodes)
    }

    /** Parse a Clash proxy node map (flow or block style). */
    private fun parseProxyNode(map: Map<*, *>, providerPrefix: String = ""): Node? {
        fun g(key: String): String? = map[key]?.toString()

        val name = g("name") ?: return null
        val type = g("type") ?: return null
        val server = g("server") ?: return null
        val port = g("port")?.toIntOrNull() ?: 0

        val prefixedName = if (providerPrefix.isNotEmpty()) "$providerPrefix-$name" else name

        return Node(
            name = prefixedName,
            type = type,
            server = server,
            port = port,
            password = g("password"),
            uuid = g("uuid"),
            cipher = g("cipher"),
            udp = g("udp")?.toBoolean() ?: false,
            tls = g("tls")?.toBoolean() ?: false,
            sni = g("sni") ?: g("servername"),
            alpn = parseAlpn(g("alpn")),
            fingerprint = g("fingerprint") ?: g("client-fingerprint"),
            network = g("network") ?: "tcp",
            wsPath = g("ws-path") ?: g("ws_path"),
            wsHeaders = parseHeaders(g("ws-headers") ?: g("ws_headers")),
            httpPath = g("http-path") ?: g("http_path"),
            httpHeaders = parseHeaders(g("http-headers") ?: g("http_headers")),
            upMbps = g("up")?.toIntOrNull(),
            downMbps = g("down")?.toIntOrNull(),
            authStr = g("auth-str") ?: g("auth_str"),
            method = g("method"),
            flow = g("flow"),
            alterId = g("alter-id")?.toIntOrNull() ?: g("alter_id")?.toIntOrNull(),
            security = g("security"),
        )
    }

    /** Parse ALPN CSV string into list. */
    private fun parseAlpn(raw: String?): List<String> =
        raw?.split(",")?.map { it.trim() }?.filter { it.isNotBlank() } ?: emptyList()

    /** Parse simple "k1:v1,k2:v2" header string into map. */
    private fun parseHeaders(raw: String?): Map<String, String> {
        if (raw == null || raw.isBlank()) return emptyMap()
        val map = mutableMapOf<String, String>()
        for (pair in raw.split(",")) {
            val kv = pair.split(":", limit = 2)
            if (kv.size == 2) map[kv[0].trim()] = kv[1].trim()
        }
        return map
    }

    // ===== Share-link parsers =====

    private fun parseShadowsocks(uri: URI, name: String): Node? {
        // ss://base64(method:password)@server:port?params#name
        // ss://base64(method:password@server:port)?params#name  (legacy SIP002)
        val userInfo = uri.userInfo ?: return null
        val (method, password, host, port) = parseSsUserInfo(userInfo, uri)
        val qp = parseQuery(uri.rawQuery)
        return Node(
            name = name,
            type = "ss",
            server = host,
            port = port,
            cipher = method,
            password = password,
            plugin = qp["plugin"],
            pluginOpts = qp["plugin-opts"],
            udp = qp["udp"]?.toBoolean() ?: false,
        )
    }

    private fun parseSsUserInfo(userInfo: String, uri: URI): Array<String> {
        val (credPart, hostPart): Pair<String, Array<String>> = if (userInfo.contains("@")) {
            val parts = userInfo.split("@")
            val cred = try { String(Base64.getDecoder().decode(parts[0]), Charsets.UTF_8) } catch (e: Exception) { return arrayOf("", "", "", "0") }
            val hp = parts[1].split(":", limit = 2).toTypedArray()
            cred to hp
        } else {
            val decoded = try { String(Base64.getDecoder().decode(userInfo), Charsets.UTF_8) } catch (e: Exception) { return arrayOf("", "", "", "0") }
            val hp = arrayOf(uri.host ?: "", uri.port.toString())
            decoded to hp
        }
        val credParts = credPart.split(":", limit = 2)
        val method = if (credParts.size >= 1) credParts[0] else ""
        val password = if (credParts.size >= 2) credParts[1] else ""
        val hpParts = hostPart
        val host = if (hpParts.size >= 1) hpParts[0] else ""
        val portStr = if (hpParts.size >= 2) hpParts[1] else "0"
        val port = portStr.toIntOrNull() ?: 0
        return arrayOf(method, password, host, port.toString())
    }

    private fun parseVmess(uri: URI, name: String): Node? {
        // vmess://base64(json)
        val b64 = uri.schemeSpecificPart
        val json = try { String(Base64.getDecoder().decode(b64), Charsets.UTF_8) } catch (e: Exception) { return null }
        val obj = try { kotlinx.serialization.json.Json.decodeFromString<com.clashedge.android.subscription.VmessConfig>(json) } catch (e: Exception) { return null }
        val port = obj.port.toIntOrNull() ?: 443
        return Node(
            name = name,
            type = "vmess",
            server = obj.add,
            port = port,
            uuid = obj.id,
            alterId = obj.aid.toIntOrNull() ?: 0,
            cipher = obj.scy,
            security = obj.security,
            tls = obj.tls == "tls",
            sni = obj.sni,
            fingerprint = obj.fp,
            network = obj.net ?: "tcp",
            wsPath = obj.path,
            wsHeaders = parseHeaders(obj.host?.let { "Host:$it" }),
            httpPath = obj.path,
            httpHeaders = parseHeaders(obj.host?.let { "Host:$it" }),
        )
    }

    private fun parseVless(uri: URI, name: String): Node? {
        // vless://uuid@server:port?params#name
        val qp = parseQuery(uri.rawQuery)
        val port = uri.port
        val uuid = uri.userInfo?.split("@")?.first() ?: ""
        return Node(
            name = name,
            type = "vless",
            server = uri.host ?: "",
            port = port,
            realityPublicKey = qp["pbk"],
            realityShortId = qp["sid"],
            grpcServiceName = qp["serviceName"],
            uuid = uuid,
            flow = qp["flow"],
            security = qp["security"],
            tls = qp["security"] == "tls" || qp["security"] == "reality",
            sni = qp["sni"],
            fingerprint = qp["fp"] ?: qp["client-fingerprint"],
            network = qp["type"] ?: "tcp",
            wsPath = qp["path"],
            wsHeaders = parseHeaders(qp["host"]?.let { "Host:$it" }),
        )
    }

    private fun parseTrojan(uri: URI, name: String): Node? {
        // trojan://password@server:port?params#name
        val qp = parseQuery(uri.rawQuery)
        val port = uri.port
        val password = uri.userInfo?.split("@")?.first() ?: ""
        return Node(
            name = name,
            type = "trojan",
            server = uri.host ?: "",
            port = port,
            skipCertVerify = qp["allowInsecure"] == "1",
            password = password,
            tls = true,
            sni = qp["sni"] ?: uri.host ?: "",
            fingerprint = qp["fp"] ?: qp["client-fingerprint"],
            network = qp["type"] ?: "tcp",
            wsPath = qp["path"],
            wsHeaders = parseHeaders(qp["host"]?.let { "Host:$it" }),
            alpn = parseAlpn(qp["alpn"]),
        )
    }

    private fun parseHysteria2(uri: URI, name: String): Node? {
        // hysteria2://auth@server:port?params#name
        val qp = parseQuery(uri.rawQuery)
        val port = uri.port
        val password = uri.userInfo?.split("@")?.first() ?: ""
        return Node(
            name = name,
            type = "hysteria2",
            server = uri.host ?: "",
            port = port,
            skipCertVerify = qp["insecure"] == "1",
            password = password,
            sni = qp["sni"] ?: uri.host ?: "",
            alpn = parseAlpn(qp["alpn"]),
            obfs = qp["obfs"],
            obfsPassword = qp["obfs-password"],
        )
    }

    private fun parseTuic(uri: URI, name: String): Node {
        // tuic://uuid:password@server:port?params#name
        val userInfo = uri.userInfo ?: return null
        val parts = userInfo.split(":", limit = 2)
        val uuid = parts[0]
        val password = if (parts.size >= 2) parts[1] else ""
        val qp = parseQuery(uri.rawQuery)
        val port = uri.port
        return Node(
            name = name,
            type = "tuic",
            server = uri.host ?: "",
            port = port,
            uuid = uuid,
            password = password,
            congestionController = qp["congestion_control"] ?: qp["congestion-controller"],
            udpRelayMode = qp["udp_relay_mode"] ?: qp["udp-relay-mode"],
            sni = qp["sni"] ?: uri.host ?: "",
            alpn = parseAlpn(qp["alpn"]),
        )
    }

    /** Parse query string into map. */
    private fun parseQuery(raw: String?): Map<String, String> {
        if (raw == null || raw.isBlank()) return emptyMap()
        val map = mutableMapOf<String, String>()
        for (pair in raw.split("&")) {
            val kv = pair.split("=", limit = 2)
            val key = try { URLDecoder.decode(kv[0], "UTF-8") } catch (e: Exception) { kv[0] }
            val value = if (kv.size == 2) try { URLDecoder.decode(kv[1], "UTF-8") } catch (e: Exception) { kv[1] } else ""
            map[key] = value
        }
        return map
    }

    /** Deduplicate by name; reserved names get "(node)" suffix to avoid collision with built-in groups. */
    private fun deduplicate(nodes: List<Node>): List<Node> {
        val seen = mutableSetOf<String>()
        val out = mutableListOf<Node>()
        val reserved = setOf("DIRECT", "REJECT", "FINAL", "PASS", "人工优选", "自动选择", "故障转移", "负载均衡", "Global", "Proxy", "Others")
        for (n in nodes) {
            var name = n.name
            val isReserved = reserved.any { it.equals(name, ignoreCase = true) }
            if (seen.contains(name) || isReserved) {
                name = "$name (node)"
                if (seen.contains(name)) continue // already added the renamed variant
            }
            seen.add(name)
            out.add(n.copy(name = name))
        }
        return out
    }
}

/** Vmess share-link JSON payload (subset we care about). */
@kotlinx.serialization.Serializable
private data class VmessConfig(
    val v: String? = null,
    val ps: String? = null,
    val add: String = "",
    val port: String = "443",
    val id: String = "",
    val aid: String = "0",
    val scy: String = "auto",
    val net: String? = null,
    val type: String? = null,
    val host: String? = null,
    val path: String? = null,
    val tls: String? = null,
    val sni: String? = null,
    val fp: String? = null,
    val alpn: String? = null,
)
