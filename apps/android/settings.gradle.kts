pluginManagement {
    repositories {
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        // Prefer public mirrors to avoid Maven Central HTTP 429 rate limiting in CI.
        // The original repositories remain as fallbacks if a mirror is unavailable.
        maven { url = uri("https://maven.aliyun.com/repository/public") }
        maven { url = uri("https://repo.huaweicloud.com/repository/maven/") }
        mavenCentral()
        maven { url = uri("https://maven.aliyun.com/repository/gradle-plugin") }
        gradlePluginPortal()
        // Mihomo Android core (AAR / JNI) is published on JitPack by MetaCubeX.
        maven { url = uri("https://jitpack.io") }
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        // Mirror Maven Central to reduce CI failures from upstream rate limiting.
        maven { url = uri("https://maven.aliyun.com/repository/public") }
        maven { url = uri("https://repo.huaweicloud.com/repository/maven/") }
        mavenCentral()
        // Mihomo Android core (AAR / JNI).
        maven { url = uri("https://jitpack.io") }
        // Local AAR for mihomo-core (built via hybrid-build-mihomo-aar.yml)
        flatDir { dirs(":app:libs") }
    }
}

rootProject.name = "ClashEdge"
include(":app")
