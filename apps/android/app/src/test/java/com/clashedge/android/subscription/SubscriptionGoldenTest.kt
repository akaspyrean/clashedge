package com.clashedge.android.subscription

import com.clashedge.android.model.Node
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Cross-platform subscription contract test.
 *
 * Runs the Android parser over the same fixtures Windows uses and compares every
 * expected field (credentials included) with the parsed Node. This replaces the
 * previous "RED LIGHT" placeholder that only checked whether a hard-coded field
 * list was retained, without ever parsing a fixture.
 */
class SubscriptionGoldenTest {

    @Test
    fun androidParserMatchesSharedGoldenFixtures() {
        val fixturesDir = fixturesDir()
        val inputs = fixturesDir.listFiles()
            ?.filter { it.isFile && (it.extension == "yaml" || it.extension == "txt") }
            ?.sortedBy { it.name }
            .orEmpty()
        assertTrue("no fixture inputs found under ${fixturesDir.absolutePath}", inputs.isNotEmpty())

        val failures = mutableListOf<String>()
        for (input in inputs) {
            val expectedFile = File(fixturesDir, "${input.nameWithoutExtension}.expected.json")
            if (!expectedFile.isFile) {
                failures.add("${input.name}: missing ${expectedFile.name}")
                continue
            }
            val expected = Json.parseToJsonElement(expectedFile.readText()) as? JsonArray
            if (expected == null) {
                failures.add("${input.name}: expected JSON is not an array")
                continue
            }
            val actual = try {
                SubscriptionParser.normalize(input.readText())
            } catch (e: Exception) {
                failures.add("${input.name}: parser threw ${e::class.java.simpleName}: ${e.message}")
                continue
            }
            compareFixture(input.name, expected, actual, failures)
        }

        assertTrue(
            "Android subscription parser drifted from the shared fixtures:\n" +
                failures.joinToString("\n"),
            failures.isEmpty(),
        )
    }

    @Test
    fun fixturesContainCredentialBearingNodes() {
        val fixturesDir = fixturesDir()
        val expectedFiles = fixturesDir.listFiles { f -> f.extension == "json" }.orEmpty()
        assertTrue("no .expected.json files found", expectedFiles.isNotEmpty())
        val credentialKeys = setOf(
            "password", "uuid", "cipher", "alterId", "tls", "servername", "sni",
            "reality-opts", "ws-opts", "grpc-opts", "obfs-password", "flow",
        )
        val hasCredentials = expectedFiles.any { file ->
            val array = Json.parseToJsonElement(file.readText()) as? JsonArray ?: return@any false
            array.any { element -> (element as? JsonObject)?.keys?.any { it in credentialKeys } == true }
        }
        assertTrue("fixtures should contain at least one credential-bearing node", hasCredentials)
    }

    @Test
    fun reservedRenameDoesNotDropExistingSuffixedNode() {
        val body = """
            proxies:
              - { name: DIRECT, type: ss, server: 1.1.1.1, port: 8388, cipher: aes-128-gcm, password: p }
              - { name: "DIRECT (node)", type: ss, server: 2.2.2.2, port: 8388, cipher: aes-128-gcm, password: p }
              - { name: "DIRECT (node 2)", type: ss, server: 3.3.3.3, port: 8388, cipher: aes-128-gcm, password: p }
        """.trimIndent()
        val names = SubscriptionParser.normalize(body).map { it.name }
        assertEquals(listOf("DIRECT (node 3)", "DIRECT (node)", "DIRECT (node 2)"), names)
        assertEquals(names.size, names.toSet().size)
    }

    private fun compareFixture(
        fixture: String,
        expected: JsonArray,
        actual: List<Node>,
        failures: MutableList<String>,
    ) {
        if (expected.size != actual.size) {
            failures.add("$fixture: expected ${expected.size} nodes, parser returned ${actual.size}")
        }
        val byName = actual.associateBy { it.name }
        for ((index, element) in expected.withIndex()) {
            val obj = element as? JsonObject
            if (obj == null) {
                failures.add("$fixture: node #$index is not an object")
                continue
            }
            val name = (obj["name"] as? JsonPrimitive)?.contentOrNull ?: "(unnamed #$index)"
            val node = byName[name]
            if (node == null) {
                failures.add("$fixture: node '$name' missing from parser output (got ${actual.map { it.name }})")
                continue
            }
            for ((key, expectedValue) in obj) {
                val actualValue = canonicalField(node, key)
                if (actualValue === MissingField) {
                    failures.add("$fixture: node '$name': no Node field mapped for expected key '$key'")
                    continue
                }
                val expectedPlain = toPlainValue(expectedValue)
                if (expectedPlain != actualValue) {
                    failures.add("$fixture: node '$name': '$key' expected $expectedPlain, got $actualValue")
                }
            }
        }
        // Detect silently dropped nodes even when the count happens to match.
        val expectedNames = expected.mapNotNull { (it as? JsonObject)?.get("name")?.let(::plainString) }
        for (name in expectedNames) {
            if (name !in byName) failures.add("$fixture: expected node '$name' was not parsed")
        }
    }

    /** Map an expected Mihomo key to the value retained by the Android Node model. */
    private fun canonicalField(node: Node, key: String): Any? = when (key) {
        "name" -> node.name
        "type" -> node.type
        "server" -> node.server
        "port" -> node.port
        "password" -> node.password
        "uuid" -> node.uuid
        "cipher" -> node.cipher
        "alterId" -> node.alterId
        "udp" -> node.udp
        "tls" -> node.tls
        "servername" -> node.sni
        "sni" -> node.sni
        "network" -> node.network
        "skip-cert-verify" -> node.skipCertVerify
        "flow" -> node.flow
        "congestion-controller" -> node.congestionController
        "udp-relay-mode" -> node.udpRelayMode
        "alpn" -> node.alpn
        "plugin" -> node.plugin
        "obfs" -> node.obfs
        "obfs-password" -> node.obfsPassword
        "client-fingerprint" -> node.fingerprint
        "reality-opts" -> mapOf(
            "public-key" to node.realityPublicKey,
            "short-id" to node.realityShortId,
        )
        "ws-opts" -> mapOf(
            "path" to node.wsPath,
            "headers" to node.wsHeaders,
        )
        "grpc-opts" -> mapOf("grpc-service-name" to node.grpcServiceName)
        else -> MissingField
    }

    private fun toPlainValue(value: JsonElement): Any? = when (value) {
        is JsonObject -> value.entries.associate { (k, v) -> k to toPlainValue(v) }
        is JsonArray -> value.map { toPlainValue(it) }
        is JsonPrimitive -> when {
            value.isString -> value.content
            else -> value.booleanOrNull ?: value.intOrNull ?: value.contentOrNull
        }
        else -> null
    }

    private fun plainString(value: JsonElement): String? =
        (value as? JsonPrimitive)?.contentOrNull

    private fun fixturesDir(): File {
        val repoRoot = File(
            System.getProperty("clashedge.repoRoot")
                ?: File(System.getProperty("user.dir")!!).parentFile!!.parentFile!!.parentFile!!.absolutePath,
        )
        return File(repoRoot, "tests/fixtures/subscription")
    }

    private object MissingField
}
