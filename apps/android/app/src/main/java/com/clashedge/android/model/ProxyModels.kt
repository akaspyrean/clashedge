package com.clashedge.android.model

import kotlinx.serialization.Serializable

/** Real runtime state of the proxy. The UI renders exactly this. */
enum class ConnectionState {
    STOPPED,
    STARTING,
    RUNNING,
    STOPPING,
    ERROR,
}

/** Proxy group tree returned by the Mihomo gomobile bridge. */
@Serializable
data class ProxyGroup(
    val name: String,
    val type: String,
    val nodes: List<ProxyInfo>,
    val now: String? = null,
)

/** A subscription-derived provider list (only nodes are imported, like Windows). */
@Serializable
data class Profile(
    val id: String,
    val name: String,
    val subscribeUrl: String? = null,
    // Raw subscription payload; parsed by the shared Rust core on demand.
    val content: String = "",
)

@Serializable
data class LogEntry(
    val time: Long,
    val level: String,
    val message: String,
)

/** Mihomo 返回的代理节点信息（JSON 解析用）。 */
@Serializable
data class ProxyInfo(
    val name: String,
    val type: String,
    val server: String = "",
    val port: Int = 0,
    val udp: Boolean = false,
    val alive: Boolean = false,
    val delay: Int = 0,
)
