package com.clashedge.android.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.Json

/**
 * JNI bridge to the shared Rust business core (`crates/clashedge-ffi`).
 *
 * Subscription decoding and runtime-config synthesis are NOT reimplemented in
 * Kotlin: both call the same `clashedge-core` / `clashedge-application`
 * functions the Windows shell uses. The Kotlin side only marshals strings and
 * decodes the JSON envelopes described in `crates/clashedge-ffi/src/lib.rs`.
 *
 * The native library is built for `arm64-v8a` / `armeabi-v7a` by CI and packaged
 * in `jniLibs`; `System.loadLibrary` failure therefore means a broken build and
 * must surface as an explicit error, never a silent fallback.
 */
object NativeCore {
    init {
        System.loadLibrary("clashedge_ffi")
    }

    private val json = Json { ignoreUnknownKeys = true }

    private external fun parseSubscription(payload: String): String?
    private external fun buildRuntimeConfig(mode: String, payload: String): String?
    private external fun validateNodeServer(server: String): String?
    private external fun validateNodeProtocol(yaml: String, index: Int): String?

    /** Decode a subscription body; `error != null` means nothing was imported. */
    fun parse(payload: String): ParseResult {
        val raw = parseSubscription(payload)
            ?: return ParseResult(error = "native core returned no result")
        return runCatching { json.decodeFromString<ParseResult>(raw) }
            .getOrElse { ParseResult(error = "native core response invalid: ${it.message}") }
    }

    /** Build the Mihomo YAML for [mode] from a stored profile payload. */
    fun buildConfig(mode: String, payload: String): ConfigResult {
        val raw = buildRuntimeConfig(mode, payload)
            ?: return ConfigResult(error = "native core returned no result")
        return runCatching { json.decodeFromString<ConfigResult>(raw) }
            .getOrElse { ConfigResult(error = "native core response invalid: ${it.message}") }
    }

    /** `null` = the server address passes the SSRF pre-check. */
    fun checkNodeServer(server: String): String? = validateNodeServer(server)

    /** `null` = the node protocol fields are valid. */
    fun checkNodeProtocol(yaml: String, index: Int): String? = validateNodeProtocol(yaml, index)
}

/** Envelope returned by `parseSubscription`; `nodes` stays opaque to the shell. */
@Serializable
data class ParseResult(
    @SerialName("node_count") val nodeCount: Int = 0,
    val warnings: List<String> = emptyList(),
    val error: String? = null,
)

/** Envelope returned by `buildRuntimeConfig`. */
@Serializable
data class ConfigResult(
    val config: String? = null,
    val nodes: Int = 0,
    val warnings: List<String> = emptyList(),
    val error: String? = null,
)
