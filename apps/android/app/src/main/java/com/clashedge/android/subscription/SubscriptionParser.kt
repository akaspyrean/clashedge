package com.clashedge.android.subscription

import com.clashedge.android.model.Node
import kotlinx.serialization.json.Json
import org.yaml.snakeyaml.Yaml
import java.net.URI
import java.net.URLDecoder
import java.util.Base64

/**
 * Pure subscription payload parser: no Android Context, no network, no logging.
 *
 * Supported payloads:
 *  1. Clash YAML with a top-level "proxies:" list (plus inline "proxy-providers:").
 *  2. A Base64-encoded URI share-link list.
 *  3. A plain-text URI share-link list (one link per line).
 *
 * The field contract is pinned by the shared fixtures in
 * `tests/fixtures/subscription` and exercised by `SubscriptionGoldenTest`.
 * Network I/O and health notifications live in [SubscriptionRepository].
 */
object SubscriptionParser {

    /** URI schemes this parser understands; anything else is an explicit error. */
    private val SUPPORTED_SCHEMES = setOf("ss", "vmess", "vless", "trojan", "hysteria2", "hy2", "tuic")

    /** Normalize a subscription payload (YAML / Base64 / URI list) into [Node]s. */
    fun normalize(body: String): List<Node> = when {
        looksLikeUriList(body) -> parseUriList(body)
        looksLikeBase64(body) -> parseBase64(body)
        else -> parseYaml(body)
    }

    private fun looksLikeUriList(s: String): Boolean {
        for (raw in s.lineSequence()) {
            val line = raw.trim()
            if (line.isEmpty() || line.startsWith("#")) continue
            val scheme = line.substringBefore("://", "").lowercase()
            return scheme in SUPPORTED_SCHEMES
        }
        return false
    }

    private fun looksLikeBase64(s: String): Boolean {
        val t = s.trim()
        if (t.length < 16) return false
        if (t.contains(":") || t.contains("#")) return false
        for (ch in t) {
            val ok = ch in 'A'..'Z' || ch in 'a'..'z' || ch in '0'..'9' ||
                ch == '+' || ch == '/' || ch == '=' || ch == '-' || ch == '_' ||
                ch == '\r' || ch == '\n' || ch == ' '
            if (!ok) return false
        }
        return try {
            decodeBase64(t)
            true
        } catch (e: IllegalArgumentException) {
            false
        }
    }

    private fun decodeBase64(raw: String): ByteArray {
        val cleaned = raw.filterNot { it.isWhitespace() }
        return try {
            Base64.getDecoder().decode(cleaned)
        } catch (e: IllegalArgumentException) {
            Base64.getUrlDecoder().decode(cleaned)
        }
    }

    private fun parseBase64(b64: String): List<Node> {
        val decoded = try {
            String(decodeBase64(b64.trim()), Charsets.UTF_8)
        } catch (e: IllegalArgumentException) {
            throw IllegalStateException("Base64 decode failed: " + e.message)
        }
        return parseUriList(decoded)
    }

    private fun parseUriList(text: String): List<Node> {
        val nodes = mutableListOf<Node>()
        for (raw in text.lineSequence()) {
            val line = raw.trim()
            if (line.isEmpty() || line.startsWith("#")) continue
            nodes.add(parseShareLink(line))
        }
        return deduplicate(nodes)
    }

    /** Parse one share link; unsupported schemes raise instead of silently dropping. */
    private fun parseShareLink(raw: String): Node {
        val scheme = raw.substringBefore("://", "").lowercase()
        if (scheme !in SUPPORTED_SCHEMES) {
            throw IllegalStateException("unsupported share-link scheme: " + scheme)
        }
        val uri = try {
            URI(raw)
        } catch (e: Exception) {
            throw IllegalStateException("malformed share link: " + e.message)
        }
        val name = try {
            URLDecoder.decode(uri.fragment ?: "", "UTF-8").ifEmpty { "node" }
        } catch (e: Exception) {
            uri.fragment ?: "node"
        }
        return when (scheme) {
            "ss" -> parseShadowsocks(uri, name)
            "vmess" -> parseVmess(raw, name)
            "vless" -> parseVless(uri, name)
            "trojan" -> parseTrojan(uri, name)
            "hysteria2", "hy2" -> parseHysteria2(uri, name)
            "tuic" -> parseTuic(uri, name)
            else -> throw IllegalStateException("unsupported share-link scheme: " + scheme)
        }
    }

    /** Percent-decode a URI userInfo segment; invalid sequences stay as-is. */
    private fun decodedUserInfo(uri: URI): String? {
        val info = uri.userInfo ?: return null
        return try {
            URLDecoder.decode(info, "UTF-8")
        } catch (e: Exception) {
            info
        }
    }

    /** SIP002 ss://base64(method:password)@host:port — plain method:password also accepted. */
    private fun parseShadowsocks(uri: URI, name: String): Node {
        val host = uri.host ?: throw IllegalStateException("ss link has no host")
        val port = if (uri.port > 0) uri.port else 0
        val info = decodedUserInfo(uri) ?: throw IllegalStateException("ss link has no credentials")
        // SIP002 userinfo is base64(method:password); plain method:password is also
        // accepted. Decode first — the base64 text itself usually has no ':'.
        val (method, password) = try {
            val decoded = String(decodeBase64(info), Charsets.UTF_8)
            val sep = decoded.indexOf(':')
            if (sep <= 0) throw IllegalArgumentException("missing method:password")
            decoded.substring(0, sep) to decoded.substring(sep + 1)
        } catch (e: IllegalArgumentException) {
            val sep = info.indexOf(':')
            if (sep <= 0) throw IllegalStateException("ss link credentials malformed")
            info.substring(0, sep) to info.substring(sep + 1)
        }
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
            udp = qp["udp"]?.toBoolean() ?: true,
        )
    }

    /** vmess://base64(json) — the JSON payload carries server/port/uuid/transport. */
    private fun parseVmess(raw: String, name: String): Node {
        val payload = raw.substringAfter("vmess://", "").trim()
        if (payload.isEmpty()) throw IllegalStateException("vmess link has no payload")
        val json = try {
            String(decodeBase64(payload), Charsets.UTF_8)
        } catch (e: IllegalArgumentException) {
            throw IllegalStateException("vmess payload is not valid base64")
        }
        val obj = try {
            Json { ignoreUnknownKeys = true }.decodeFromString(VmessConfig.serializer(), json)
        } catch (e: Exception) {
            throw IllegalStateException("vmess payload is not valid JSON: " + e.message)
        }
        val hostHeader = obj.host?.let { "Host:" + it }
        val transport = obj.net?.lowercase() ?: "tcp"
        val tls = obj.tls == "tls" || obj.tls == "1" || obj.tls == "true"
        val displayName = obj.ps?.ifBlank { null } ?: name
        return Node(
            name = displayName,
            type = "vmess",
            server = obj.add,
            port = obj.port.toIntOrNull() ?: 443,
            uuid = obj.id,
            alterId = obj.aid.toIntOrNull() ?: 0,
            cipher = obj.scy.ifEmpty { "auto" },
            tls = tls,
            sni = if (tls) obj.sni ?: obj.host else null,
            fingerprint = obj.fp,
            alpn = parseAlpn(obj.alpn),
            network = transport,
            wsPath = if (transport == "ws") obj.path else null,
            wsHeaders = if (transport == "ws") parseHeaderPair(hostHeader) else emptyMap(),
            grpcServiceName = if (transport == "grpc") obj.path else null,
            httpPath = if (transport == "http" || transport == "h2") obj.path else null,
            httpHeaders = if (transport == "http" || transport == "h2") parseHeaderPair(hostHeader) else emptyMap(),
            udp = true,
        )
    }

    private fun parseVless(uri: URI, name: String): Node {
        val qp = parseQuery(uri.rawQuery)
        val security = qp["security"]?.lowercase() ?: "none"
        val tls = security == "tls" || security == "reality"
        val transport = qp["type"]?.lowercase() ?: "tcp"
        return Node(
            name = name,
            type = "vless",
            server = uri.host ?: throw IllegalStateException("vless link has no host"),
            port = if (uri.port > 0) uri.port else 0,
            uuid = decodedUserInfo(uri) ?: throw IllegalStateException("vless link has no uuid"),
            flow = qp["flow"],
            tls = tls,
            sni = if (tls) qp["sni"] else null,
            fingerprint = qp["fp"] ?: qp["client-fingerprint"],
            alpn = parseAlpn(qp["alpn"]),
            network = transport,
            wsPath = if (transport == "ws") qp["path"] else null,
            wsHeaders = if (transport == "ws") parseHeaderPair(qp["host"]?.let { "Host:" + it }) else emptyMap(),
            grpcServiceName = if (transport == "grpc") qp["serviceName"] ?: qp["path"] else null,
            httpPath = if (transport == "http" || transport == "h2") qp["path"] else null,
            httpHeaders = if (transport == "http" || transport == "h2") parseHeaderPair(qp["host"]?.let { "Host:" + it }) else emptyMap(),
            realityPublicKey = if (security == "reality") qp["pbk"] else null,
            realityShortId = if (security == "reality") qp["sid"] else null,
            skipCertVerify = qp["allowInsecure"] == "1" || qp["allowInsecure"] == "true" ||
                qp["allow_insecure"] == "1" || qp["allow_insecure"] == "true" ||
                qp["insecure"] == "1" || qp["insecure"] == "true",
            udp = true,
        )
    }

    private fun parseTrojan(uri: URI, name: String): Node {
        val qp = parseQuery(uri.rawQuery)
        val transport = qp["type"]?.lowercase() ?: "tcp"
        return Node(
            name = name,
            type = "trojan",
            server = uri.host ?: throw IllegalStateException("trojan link has no host"),
            port = if (uri.port > 0) uri.port else 0,
            password = decodedUserInfo(uri) ?: throw IllegalStateException("trojan link has no password"),
            udp = true,
            tls = true,
            sni = qp["sni"] ?: qp["peer"] ?: uri.host,
            fingerprint = qp["fp"] ?: qp["client-fingerprint"],
            alpn = parseAlpn(qp["alpn"]),
            network = transport,
            wsPath = if (transport == "ws") qp["path"] else null,
            wsHeaders = if (transport == "ws") parseHeaderPair(qp["host"]?.let { "Host:" + it }) else emptyMap(),
            grpcServiceName = if (transport == "grpc") qp["serviceName"] ?: qp["path"] else null,
            httpPath = if (transport == "http" || transport == "h2") qp["path"] else null,
            httpHeaders = if (transport == "http" || transport == "h2") parseHeaderPair(qp["host"]?.let { "Host:" + it }) else emptyMap(),
            skipCertVerify = qp["allowInsecure"] == "1" || qp["allowInsecure"] == "true" ||
                qp["insecure"] == "1" || qp["insecure"] == "true",
        )
    }

    private fun parseHysteria2(uri: URI, name: String): Node {
        val qp = parseQuery(uri.rawQuery)
        return Node(
            name = name,
            type = "hysteria2",
            server = uri.host ?: throw IllegalStateException("hysteria2 link has no host"),
            port = if (uri.port > 0) uri.port else 0,
            password = decodedUserInfo(uri) ?: throw IllegalStateException("hysteria2 link has no auth"),
            sni = qp["sni"] ?: uri.host,
            alpn = parseAlpn(qp["alpn"]),
            obfs = qp["obfs"],
            obfsPassword = qp["obfs-password"],
            skipCertVerify = qp["insecure"] == "1" || qp["insecure"] == "true",
        )
    }

    private fun parseTuic(uri: URI, name: String): Node {
        val info = decodedUserInfo(uri) ?: throw IllegalStateException("tuic link has no credentials")
        val parts = info.split(':', limit = 2)
        if (parts.isEmpty() || parts[0].isEmpty()) {
            throw IllegalStateException("tuic link credentials malformed")
        }
        val qp = parseQuery(uri.rawQuery)
        return Node(
            name = name,
            type = "tuic",
            server = uri.host ?: throw IllegalStateException("tuic link has no host"),
            port = if (uri.port > 0) uri.port else 0,
            uuid = parts[0],
            password = if (parts.size > 1) parts[1] else null,
            sni = qp["sni"] ?: uri.host,
            alpn = parseAlpn(qp["alpn"]),
            congestionController = qp["congestion_control"] ?: qp["congestion-controller"],
            udpRelayMode = qp["udp_relay_mode"] ?: qp["udp-relay-mode"],
            skipCertVerify = qp["allow_insecure"] == "1" || qp["allow_insecure"] == "true" ||
                qp["insecure"] == "1" || qp["insecure"] == "true",
        )
    }

    /** Parse a query string ("a=1&b=2") into a map with URL-decoded keys/values. */
    private fun parseQuery(raw: String?): Map<String, String> {
        if (raw.isNullOrEmpty()) return emptyMap()
        val map = mutableMapOf<String, String>()
        for (pair in raw.split('&')) {
            if (pair.isEmpty()) continue
            val kv = pair.split('=', limit = 2)
            val key = try {
                URLDecoder.decode(kv[0], "UTF-8")
            } catch (e: Exception) {
                kv[0]
            }
            val value = if (kv.size == 2) {
                try {
                    URLDecoder.decode(kv[1], "UTF-8")
                } catch (e: Exception) {
                    kv[1]
                }
            } else {
                ""
            }
            map[key] = value
        }
        return map
    }

    /** Parse a single "Key:Value" pair into a map; null/blank input yields empty. */
    private fun parseHeaderPair(raw: String?): Map<String, String> {
        if (raw.isNullOrEmpty()) return emptyMap()
        val sep = raw.indexOf(':')
        if (sep <= 0) return emptyMap()
        return mapOf(raw.substring(0, sep).trim() to raw.substring(sep + 1).trim())
    }

    /** YAML side: load the document, then walk proxies: and inline proxy-providers:. */
    private fun parseYaml(text: String): List<Node> {
        val data = try {
            Yaml().load(text) as? Map<*, *> ?: return emptyList()
        } catch (e: Exception) {
            throw IllegalStateException("YAML parse failed: " + e.message)
        }
        val nodes = mutableListOf<Node>()
        val proxies = data["proxies"] as? List<*>
        if (proxies != null) {
            for (item in proxies) {
                val map = item as? Map<*, *> ?: throw IllegalStateException("proxies entry is not a mapping")
                nodes.add(requireNotNull(parseProxyNode(map)) { "proxies entry missing name/type/server" })
            }
        }
        val providers = data["proxy-providers"] as? Map<*, *>
        if (providers != null) {
            for ((key, value) in providers) {
                val prov = value as? Map<*, *> ?: continue
                if (prov["type"] != "inline") continue
                val prefix = key?.toString() ?: "provider"
                val inline = prov["proxies"] as? List<*> ?: continue
                for (item in inline) {
                    val map = item as? Map<*, *> ?: throw IllegalStateException("inline provider entry is not a mapping")
                    val node = requireNotNull(parseProxyNode(map)) { "inline provider entry missing name/type/server" }
                    nodes.add(node.copy(name = prefix + "-" + node.name))
                }
            }
        }
        return deduplicate(nodes)
    }

    /** Convert one Clash proxy mapping into a [Node]; null when key fields are absent. */
    private fun parseProxyNode(map: Map<*, *>): Node? {
        val name = map.str("name") ?: return null
        val type = map.str("type") ?: return null
        val server = map.str("server") ?: return null
        val wsOpts = map["ws-opts"] as? Map<*, *>
        val wsHeadersMap = wsOpts?.get("headers") as? Map<*, *>
        val headers = if (wsHeadersMap != null) {
            val out = mutableMapOf<String, String>()
            for ((k, v) in wsHeadersMap) {
                if (k != null && v != null) out[k.toString()] = v.toString()
            }
            out
        } else {
            emptyMap()
        }
        val grpcOpts = map["grpc-opts"] as? Map<*, *>
        val realityOpts = map["reality-opts"] as? Map<*, *>
        return Node(
            name = name,
            type = type,
            server = server,
            port = map.str("port")?.toIntOrNull() ?: 0,
            password = map.str("password"),
            uuid = map.str("uuid"),
            cipher = map.str("cipher") ?: map.str("security"),
            udp = map.bool("udp"),
            tls = map.bool("tls"),
            sni = map.str("sni") ?: map.str("servername"),
            alpn = map.alpn("alpn"),
            fingerprint = map.str("fingerprint") ?: map.str("client-fingerprint"),
            network = map.str("network") ?: "tcp",
            wsPath = map.str("ws-path") ?: map.str("ws_path") ?: wsOpts?.str("path"),
            wsHeaders = headers,
            httpPath = map.str("http-path") ?: map.str("http_path"),
            httpHeaders = parseHeaderPair(map.str("http-headers") ?: map.str("http_headers")),
            upMbps = map.str("up")?.toIntOrNull(),
            downMbps = map.str("down")?.toIntOrNull(),
            authStr = map.str("auth-str") ?: map.str("auth_str"),
            method = map.str("method"),
            flow = map.str("flow"),
            alterId = map.str("alter-id")?.toIntOrNull() ?: map.str("alter_id")?.toIntOrNull()
                ?: map.str("alterId")?.toIntOrNull(),
            security = map.str("security"),
            congestionController = map.str("congestion-controller") ?: map.str("congestion_controller"),
            udpRelayMode = map.str("udp-relay-mode") ?: map.str("udp_relay_mode"),
            realityPublicKey = realityOpts?.str("public-key") ?: realityOpts?.str("public_key"),
            realityShortId = realityOpts?.str("short-id") ?: realityOpts?.str("short_id"),
            grpcServiceName = grpcOpts?.str("grpc-service-name") ?: grpcOpts?.str("grpc_service_name"),
            plugin = map.str("plugin"),
            pluginOpts = map.str("plugin-opts") ?: map.str("plugin_opts"),
            skipCertVerify = map.bool("skip-cert-verify") || map.bool("skip_cert_verify"),
            obfs = map.str("obfs"),
            obfsPassword = map.str("obfs-password") ?: map.str("obfs_password"),
        )
    }

    /** String lookup that accepts kebab-case and snake_case keys. */
    private fun Map<*, *>.str(key: String): String? {
        val direct = this[key]
        val found = direct ?: this[key.replace('-', '_')]
        val value = found ?: return null
        return value.toString().ifEmpty { null }
    }

    private fun Map<*, *>.bool(key: String): Boolean =
        (this[key] as? Boolean) ?: (this[key.replace('-', '_')] as? Boolean) ?: false

    /** ALPN arrives as a YAML list or a CSV string; normalize both. */
    private fun Map<*, *>.alpn(key: String): List<String> {
        val value = this[key] ?: this[key.replace('-', '_')] ?: return emptyList()
        return when (value) {
            is List<*> -> value.map { it.toString().trim() }.filter { it.isNotEmpty() }
            is String -> value.split(',').map { it.trim() }.filter { it.isNotEmpty() }
            else -> emptyList()
        }
    }

    private fun parseAlpn(raw: String?): List<String> =
        raw?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() } ?: emptyList()

    /**
     * Keep the first node per name; names colliding with built-in group names get a
     * " (node)" suffix, matching the Windows normalizer contract. A renamed node must
     * not collide with an existing node: try "(node)", "(node 2)", ... until free.
     */
    private fun deduplicate(nodes: List<Node>): List<Node> {
        val reserved = setOf(
            "DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE",
            "Global", "Proxy", "Others", "自动选择", "故障转移", "负载均衡", "人工优选",
        )
        val seen = mutableSetOf<String>()
        val unique = mutableListOf<Node>()
        for (node in nodes) {
            if (!seen.add(node.name)) continue
            unique.add(node)
        }
        val names = unique.mapTo(mutableSetOf()) { it.name }
        return unique.map { node ->
            if (reserved.any { it.equals(node.name, ignoreCase = true) }) {
                var renamed = "${node.name} (node)"
                var suffix = 2
                while (renamed in names) {
                    renamed = "${node.name} (node $suffix)"
                    suffix += 1
                }
                names.remove(node.name)
                names.add(renamed)
                node.copy(name = renamed)
            } else {
                node
            }
        }
    }
}

/** vmess share-link JSON payload (fields this parser consumes). */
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
    val security: String? = null,
)
