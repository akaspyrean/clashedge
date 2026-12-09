package com.clashedge.android.repository

import android.content.Context
import com.clashedge.android.config.AppConfigStore
import com.clashedge.android.core.NativeCore
import com.clashedge.android.model.Profile
import com.clashedge.android.subscription.SubscriptionRepository
import com.clashedge.android.util.Logger
import java.io.File
import java.util.UUID
import android.util.AtomicFile
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json

@Serializable
private data class ProfileRecord(
    val id: String,
    val name: String,
    val subscribeUrl: String? = null,
    // Raw subscription payload (YAML / Base64 / share links). The shared Rust
    // core parses it on demand, so older pipelines never need a data migration.
    val content: String = "",
)

/**
 * Profile storage + subscription import/refresh. The active profile's raw
 * payload is fed to the shared Rust runtime-config builder.
 */
class ProfileRepository(
    private val context: Context,
    private val subscriptions: SubscriptionRepository,
    private val appConfig: AppConfigStore,
) {
    private val json = Json { ignoreUnknownKeys = true }
    private val storeFile get() = File(context.filesDir, "profiles.json")
    private val editMutex = Mutex()

    private val _profiles = MutableStateFlow<List<Profile>>(emptyList())
    val profiles: StateFlow<List<Profile>> = _profiles.asStateFlow()

    init {
        // load() is now a suspend function; caller must invoke on IO dispatcher
    }

    suspend fun activeProfile(): Profile? {
        val settings = appConfig.settings.first()
        return _profiles.value.firstOrNull { it.id == settings.activeProfileId }
            ?: _profiles.value.firstOrNull()
    }

    /** Raw payload of the active profile; empty until one is imported. */
    suspend fun activePayload(): String = activeProfile()?.content.orEmpty()

    suspend fun select(id: String): Result<Unit> = runCatching {
        require(_profiles.value.any { it.id == id }) { "profile not found" }
        appConfig.setActiveProfile(id)
        Logger.info("selected profile $id")
    }

    suspend fun import(url: String, name: String): Result<Profile> = withContext(Dispatchers.IO) {
        editMutex.withLock { runCatching {
            val payload = subscriptions.fetch(url.trim())
            val parsed = NativeCore.parse(payload)
            parsed.error?.let { throw IllegalStateException("subscription invalid: $it") }
            require(parsed.nodeCount > 0) { "no usable proxies in subscription" }
            val record = ProfileRecord(
                id = UUID.randomUUID().toString(),
                name = name.ifBlank { "Subscription ${_profiles.value.size + 1}" },
                subscribeUrl = url.trim(),
                content = payload,
            )
            val updated = _profiles.value + record.toProfile()
            if (_profiles.value.isEmpty()) appConfig.setActiveProfile(record.id)
            save(updated)
            Logger.info("imported subscription with ${parsed.nodeCount} nodes")
            updated.last()
        } }
    }

    suspend fun refresh(id: String): Result<Profile> = withContext(Dispatchers.IO) {
        editMutex.withLock { runCatching {
            val current = _profiles.value.first { it.id == id }
            val url = current.subscribeUrl ?: error("profile has no subscription url")
            val payload = subscriptions.fetch(url.trim())
            val parsed = NativeCore.parse(payload)
            parsed.error?.let { throw IllegalStateException("subscription invalid: $it") }
            require(parsed.nodeCount > 0) { "no usable proxies in subscription" }
            val record = current.toRecord().copy(content = payload)
            val updated = _profiles.value.map { if (it.id == id) record.toProfile() else it }
            save(updated)
            Logger.info("refreshed subscription $id (${parsed.nodeCount} nodes)")
            updated.first { it.id == id }
        } }
    }

    suspend fun delete(id: String) = withContext(Dispatchers.IO) {
        editMutex.withLock { save(_profiles.value.filterNot { it.id == id }) }
    }

    /**
     * Runtime rule dir (filesDir/rules). The real rule sets are pinned in `assets.lock.json` (staged by `scripts/assets/prepare.ps1`)
     * at the repo root and should be copied into assets/ at build time; until then
     * placeholders keep the config loadable. This matches the shared rule set
     * (direct / proxy / media / ai / ad) used by Windows.
     */
    suspend fun rulesDir(): String = withContext(Dispatchers.IO) {
        val dir = File(context.filesDir, "rules")
        if (!dir.exists()) dir.mkdirs()
        ensureRuleFiles(dir)
        dir.absolutePath
    }

    private fun ensureRuleFiles(dir: File) {
        val names = listOf("direct", "proxy", "media", "ai", "ad")
        if (names.all { File(dir, "$it.yaml").exists() }) return
        copyYamlFromAssets(dir, names)
        if (!names.all { File(dir, "$it.yaml").exists() }) {
            writePlaceholderRules(dir, names)
        }
    }

    private fun copyYamlFromAssets(dir: File, names: List<String>) {
        var anyCopied = false
        for (name in names) {
            try {
                context.assets.open("rules/$name.yaml").use { input ->
                    File(dir, "$name.yaml").writeBytes(input.readBytes())
                }
                anyCopied = true
                Logger.info("copied rule set $name.yaml")
            } catch (e: Exception) {
                Logger.warn("failed to copy $name.yaml: $e")
            }
        }
        if (anyCopied) Logger.info("bundled rule sets copied into data dir")
    }

    private fun writePlaceholderRules(dir: File, names: List<String>) {
        names.forEach { name ->
            val f = File(dir, "$name.yaml")
            if (!f.exists()) f.writeText("# placeholder $name rules — replaced from the staged built-in rules\n")
        }
        Logger.warn("built-in rules not bundled yet; using placeholders")
    }

    private fun save(updated: List<Profile>) {
        val bytes = json.encodeToString(updated.map { it.toRecord() }).toByteArray(Charsets.UTF_8)
        val atomic = AtomicFile(storeFile)
        val out = atomic.startWrite()
        try {
            out.write(bytes)
            atomic.finishWrite(out)
        } catch (e: Throwable) {
            atomic.failWrite(out)
            throw e
        }
        _profiles.value = updated
    }

    suspend fun load() = withContext(Dispatchers.IO) {
        editMutex.withLock {
            val records = runCatching {
                val atomic = AtomicFile(storeFile)
                json.decodeFromString<List<ProfileRecord>>(atomic.openRead().bufferedReader().use { it.readText() })
            }.onFailure { e ->
                Logger.warn("profiles.json parse failed, using empty list: $e")
            }.getOrDefault(emptyList())
            _profiles.value = records.map { it.toProfile() }
        }
    }

    private fun Profile.toRecord(): ProfileRecord =
        ProfileRecord(id, name, subscribeUrl, content)

    private fun ProfileRecord.toProfile(): Profile =
        Profile(id, name, subscribeUrl, content = content)
}
