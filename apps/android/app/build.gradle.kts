import java.io.File
import java.util.Base64

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.serialization)
}

// 版本号控制与 Windows 一致（src-tauri/src/update/mod.rs::current_version）：
// release tag 是唯一版本来源，CI 通过 CLASHEDGE_RELEASE_VERSION 注入；
// 本地开发构建回退为 "dev"。
val releaseVersion: String = System.getenv("CLASHEDGE_RELEASE_VERSION") ?: "dev"

// versionCode 由语义化版本确定性推导（dev 固定为 1）。预发布 / 构建后缀
// （-beta.1、-rc.1、+build）只影响 versionName，不参与 versionCode：
// 否则 beta 包会退回 versionCode=1，无法覆盖安装上一个正式版。
val semver = Regex("""^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$""")
val releaseVersionCode: Int = semver.find(releaseVersion)?.destructured?.let { (major, minor, patch) ->
    major.toInt() * 1_000_000 + minor.toInt() * 1_000 + patch.toInt()
} ?: 1

android {
    namespace = "com.clashedge.android"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.clashedge.android"
        minSdk = 26
        targetSdk = 34
        versionCode = releaseVersionCode
        versionName = releaseVersion

        vectorDrawables {
            useSupportLibrary = true
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            // Signing config: injected via CI secrets (ANDROID_KEYSTORE_BASE64, ANDROID_KEY_ALIAS,
            // ANDROID_KEY_PASSWORD, ANDROID_STORE_PASSWORD). If any is missing, the release
            // artifact stays unsigned (local dev behavior).
            val storeB64 = System.getenv("ANDROID_KEYSTORE_BASE64")
            val alias = System.getenv("ANDROID_KEY_ALIAS")
            val keyPass = System.getenv("ANDROID_KEY_PASSWORD")
            val storePass = System.getenv("ANDROID_STORE_PASSWORD")
            if (!storeB64.isNullOrBlank() && !alias.isNullOrBlank() &&
                !keyPass.isNullOrBlank() && !storePass.isNullOrBlank()) {
                // Write keystore to a temp file that is deleted on exit (not in build/ dir),
                // preventing CI cache from persisting the decoded keystore.
                val jksFile = File.createTempFile("keystore", ".jks").apply { deleteOnExit() }
                jksFile.writeBytes(Base64.getDecoder().decode(storeB64))
                signingConfig = signingConfigs.create("release") {
                    storeFile = jksFile
                    storePassword = storePass
                    keyAlias = alias
                    keyPassword = keyPass
                }
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
        isCoreLibraryDesugaringEnabled = true
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Kotlin 1.9.x has no org.jetbrains.kotlin.plugin.compose (2.0+ only):
    // the compiler extension is pinned via composeOptions instead.
    composeOptions {
        kotlinCompilerExtensionVersion = libs.versions.composeCompiler.get()
    }

    // gomobile 的 libgojni.so 每个 ABI 约 80MB；四个 ABI 全打包会把 universal APK
    // 撑到 360MB。真实设备只有 arm64-v8a / armeabi-v7a 两种，改为按 ABI 拆分产出，
    // universalApk=false 确保不再生成包含全部 .so 的巨型 APK。
    splits {
        abi {
            isEnable = true
            reset()
            include("arm64-v8a", "armeabi-v7a")
            isUniversalApk = false
        }
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }

    // D4-3: shared golden fixtures (repo root tests/fixtures/subscription) are
    // visible to JVM unit tests via file paths rooted at the module dir
    // (Gradle runs Android unit tests with working dir = this module).
testOptions {
    unitTests.all {
        it.systemProperty("clashedge.repoRoot", rootProject.projectDir.parentFile.parentFile.absolutePath)
    }
}
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.activity.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.core)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.okhttp)
    implementation(libs.datastore.preferences)
    implementation(libs.kotlinx.serialization.json)
    implementation(libs.kotlinx.coroutines.android)
    // Mihomo Android core (AAR / JNI) — built from source via hybrid-build-mihomo-aar.yml
    // Place mihomo-core.aar in app/libs/ to enable (auto-detected).
    val mihomoAar = file("libs/mihomo-core.aar")
    if (releaseVersion != "dev") {
        check(mihomoAar.isFile) {
            "Release requires Mihomo AAR at ${mihomoAar.absolutePath}; refusing an inert APK"
        }
    }
    if (mihomoAar.isFile) {
        implementation(files(mihomoAar))
    }
    debugImplementation(libs.androidx.compose.ui.tooling)
    coreLibraryDesugaring(libs.desugar)

    testImplementation(libs.junit)
}

// The shared Rust core (crates/clashedge-ffi) is cross-compiled per ABI by CI
// into src/main/jniLibs before Gradle runs. A release build without it would
// look fine but fail at the first subscription import, so fail the build early.
if (releaseVersion != "dev") {
    val missing = listOf("arm64-v8a", "armeabi-v7a")
        .map { File(projectDir, "src/main/jniLibs/$it/libclashedge_ffi.so") }
        .filterNot { it.isFile }
    check(missing.isEmpty()) {
        "Release requires the shared Rust core in jniLibs; missing: " +
            missing.joinToString { it.absolutePath }
    }
}
