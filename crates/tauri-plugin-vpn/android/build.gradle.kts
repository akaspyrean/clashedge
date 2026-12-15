import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.clashedge.vpn"
    // Must be >= the SDK the Tauri Android API module was built against
    // (':tauri-android' currently requires 36+; the generated app uses 37).
    compileSdk = 37

    defaultConfig {
        // Mihomo's gomobile AAR requires API 26.
        minSdk = 26
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_17
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.9.0")
    implementation("androidx.appcompat:appcompat:1.6.0")
    implementation(project(":tauri-android"))

    // Mihomo core (gomobile AAR). Build/CI stages it here from the Go wrapper;
    // a checkout without it still compiles and the bridge reports "core not
    // bundled" at runtime instead of pretending the VPN is connected.
    val mihomoAar = file("libs/mihomo-core.aar")
    if (mihomoAar.isFile) {
        implementation(files(mihomoAar))
    }
}
