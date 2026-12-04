package com.clashedge.android.config

import com.clashedge.android.model.Node
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RuntimeConfigGeneratorTest {
    @Test fun wsOptionsUseNestedMihomoShape() {
        val node = Node(
            name = "node", type = "vmess", server = "example.com", port = 443,
            network = "ws", wsPath = "/ws", wsHeaders = mapOf("Host" to "edge.example.com")
        )
        val config = RuntimeConfigGenerator.build("rule", listOf(node), "/data/rules")
        assertTrue(config.contains("ws-opts: { path: \"/ws\", headers: { \"Host\": \"edge.example.com\" } }"))
        assertFalse(config.contains("ws-headers:"))
    }

    @Test fun quotedNodeValuesCannotInjectNewYamlLines() {
        val node = Node(name = "bad\nmode: direct", type = "ss", server = "example.com", port = 443)
        val config = RuntimeConfigGenerator.build("rule", listOf(node), "/data/rules")
        assertTrue(config.contains("bad\\nmode: direct"))
        assertFalse(config.contains("bad\nmode: direct"))
    }

    @Test fun credentialAndTransportFieldsSurviveConfigGeneration() {
        val node = Node(
            name = "reality-grpc", type = "vless", server = "r.example", port = 443,
            uuid = "22222222-2222-2222-2222-222222222222", tls = true, sni = "www.example",
            fingerprint = "chrome", alpn = listOf("h2"), skipCertVerify = true,
            network = "grpc", grpcServiceName = "svc", flow = "xtls-rprx-vision",
            realityPublicKey = "PUB", realityShortId = "ab",
        )
        val config = RuntimeConfigGenerator.build("rule", listOf(node), "/data/rules")
        assertTrue(config.contains("servername: \"www.example\""))
        assertTrue(config.contains("client-fingerprint: \"chrome\""))
        assertTrue(config.contains("skip-cert-verify: true"))
        assertTrue(config.contains("grpc-opts: { grpc-service-name: \"svc\" }"))
        assertTrue(config.contains("reality-opts: { public-key: \"PUB\", short-id: \"ab\" }"))
        assertTrue(config.contains("flow: \"xtls-rprx-vision\""))
    }

    @Test fun hysteriaAndTuicOptionsSurviveConfigGeneration() {
        val hy = Node(
            name = "hy", type = "hysteria2", server = "h.example", port = 8443,
            password = "pw", sni = "h.example", obfs = "salamander", obfsPassword = "op",
            skipCertVerify = true, upMbps = 100, downMbps = 200,
        )
        val tu = Node(
            name = "tu", type = "tuic", server = "u.example", port = 443,
            uuid = "uuid", password = "pw", sni = "u.example",
            congestionController = "bbr", udpRelayMode = "native", alpn = listOf("h3"),
        )
        val config = RuntimeConfigGenerator.build("rule", listOf(hy, tu), "/data/rules")
        assertTrue(config.contains("obfs: \"salamander\""))
        assertTrue(config.contains("obfs-password: \"op\""))
        assertTrue(config.contains("up: 100"))
        assertTrue(config.contains("down: 200"))
        assertTrue(config.contains("congestion-controller: \"bbr\""))
        assertTrue(config.contains("udp-relay-mode: \"native\""))
    }

    @Test fun generatedConfigParsesAsYaml() {
        val node = Node(
            name = "reality-grpc", type = "vless", server = "r.example", port = 443,
            uuid = "uuid", tls = true, sni = "www.example", skipCertVerify = true,
            network = "grpc", grpcServiceName = "svc",
            realityPublicKey = "PUB", realityShortId = "ab",
        )
        val config = RuntimeConfigGenerator.build("rule", listOf(node), "/data/rules")
        val root = org.yaml.snakeyaml.Yaml().load<Map<String, Any>>(config)
        val proxy = (root["proxies"] as List<*>).single() as Map<*, *>
        assertEquals("vless", proxy["type"])
        assertEquals("www.example", proxy["servername"])
        assertEquals(true, proxy["skip-cert-verify"])
        assertEquals("svc", (proxy["grpc-opts"] as Map<*, *>)["grpc-service-name"])
        assertEquals("PUB", (proxy["reality-opts"] as Map<*, *>)["public-key"])
        assertEquals("ab", (proxy["reality-opts"] as Map<*, *>)["short-id"])
    }

    /**
     * P0 稳定性（与 Windows 端同步）：
     * - P0-1 选择持久化：profile.store-selected / store-fake-ip 必须写入，
     *   配置重载后手动选择由 mihomo cache.db 恢复；
     * - P0-2 探测盲区收敛：interval 300→120 + max-failed-times=2。
     */
    @Test fun persistsSelectionAndShrinksProbeBlindWindow() {
        val node = Node(name = "n1", type = "ss", server = "example.com", port = 443)
        val config = RuntimeConfigGenerator.build("rule", listOf(node), "/data/rules")
        assertTrue(config.contains("store-selected: true"))
        assertTrue(config.contains("store-fake-ip: true"))
        assertTrue(config.contains("interval: 120"))
        assertTrue(config.contains("max-failed-times: 2"))
        assertTrue(config.contains("keep-alive-interval: 30"))
        assertTrue(config.contains("global-client-fingerprint: chrome"))
        assertFalse(config.contains("interval: 300"))
    }
}
