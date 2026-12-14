# ClashEdge for Android

Lightweight / Simple / Mihomo-based Clash client for Android.

## Status: preview (in the release chain since v0.1.0)

Android ships as a **preview**: the APK is built, signed and published by the
release workflow (`android-build` job, v0.1.0 was the first tagged release to
include it). It is installable and exercises the full UI / VPN permission flow.
Subscription parsing and runtime-config synthesis now come from the shared Rust
core; the Mihomo AAR is wired through `MihomoCore`, but real-device traffic is
still unverified (no device in CI).

## Tauri Android target (migration path)

The unified Tauri app generates its own Android project (`tauri android init`)
and builds a debug APK; the `android-tauri` CI job first went green on PR #191.
It replaces the Compose UI only after the Tauri build and real-device VPN checks
pass. Locally this cannot run without a JDK and Android SDK. The generated
project is uploaded from CI (source tree + APK only) for the migration work.
Current state (as of 2026-12-09):

- **Release chain integrated**: `android-build` runs in `release.yml` with the
  `release` environment; the APK and its `.sha256` are attached to every
  release. CI fails if the workflow stops referencing `apps/android`.
- **Gradle wrapper checked in** (pinned 8.7): `assembleRelease` /
  `assembleDebug` build from a clean checkout after staging the rule assets.
- **Release signing configured**: keystore (JKS) + passwords are injected via
  environment secrets (`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEY_ALIAS`,
  `ANDROID_KEY_PASSWORD`, `ANDROID_STORE_PASSWORD`); nothing is committed.
- **Version from tag only**: `CLASHEDGE_RELEASE_VERSION` injected by CI;
  `versionCode` = `major*1_000_000 + minor*1_000 + patch` (v0.1.0 → 1000).
- **Mihomo core via AAR/JNI**: the Android core is built from source by
  `android-mihomo-aar.yml`, downloaded into `app/libs/` and called through the
  `MihomoCore` adapter (`mihomo/MihomoCore.kt`). Real-device traffic
  verification is still pending because CI has no attached device.
- **Subscription parsing uses the shared Rust core**: `crates/clashedge-ffi`
  exposes JNI entry points (`NativeCore.kt`) that call the exact
  `clashedge-core` / `clashedge-application` functions the Windows shell uses.
  Kotlin no longer carries its own parser or runtime-config generator, so the
  two platforms cannot drift. The shared fixtures in
  `tests/fixtures/subscription` are exercised by the Rust tests, and Android CI
  cross-compiles both ABIs and asserts that `libclashedge_ffi.so` is packaged in
  the APK. Profiles now persist the raw subscription body; profiles saved by a
  pre-R02 build (which stored a parsed node list) must be refreshed/re-imported
  once.
- **Local build baseline (2026-12-04)**: JDK 17 + SDK 34, `assembleDebug`
  succeeds; debug APK is 12.6 MiB. JVM unit tests for the old Kotlin parser and
  config generator were removed with that code; parsing/config correctness is
  covered by `cargo test -p clashedge-core -p clashedge-ffi`.

Prerequisites before Android can leave the preview stage:

1. Reproducible build — **DONE** (pinned gradle wrapper, clean toolchain JDK 17 / compileSdk 34).
2. Release signing — **DONE** (JKS keystore via environment secrets).
3. Real Mihomo integration: the AAR/JNI artifact is pinned and wired; the
   remaining step is a real-device traffic verification (no device in CI).
4. ProGuard / R8: rules verified against the real Mihomo integration (the
   current `app/proguard-rules.pro` only keeps the placeholder package).
5. Data / backup strategy: decide and document backup / uninstall behavior
   for profiles and settings.
6. Device testing: real-device matrix (Android 8+, OEM background-kill
   behavior, VpnService permission flows).

- **UI**: Kotlin + Jetpack Compose (Material 3)
- **Network**: Android `VpnService` → TUN → Mihomo core (AAR / JNI)
- **Rules**: same default rule set as Windows (pinned in `assets.lock.json`), same proxy-group names

## Architecture

```
UI (Compose)
  ↓
Application Service (ProxyCoordinator — single source of truth)
  ↓
Shared Rust core (clashedge-ffi / JNI: parser + runtime-config builder)
  ↓
VpnService / Mihomo Adapter (MihomoCore)
  ↓
Mihomo Core (rules, DNS, groups, nodes)
```

The UI never talks to the core directly; it renders `ProxyCoordinator`'s
`StateFlow` (the real runtime state). Any abnormal exit / killed service flips the
state to `STOPPED`/`ERROR` — the UI can never show a fake "connected".

## Build

> Version control matches Windows (`src-tauri/src/update/mod.rs::current_version`):
> the release tag is the single version source — no source file is bumped. The
> version is injected at build time via `CLASHEDGE_RELEASE_VERSION`; without it
> the build reports `dev`. `versionCode` derives deterministically from
> `x.y.z` as `x*1_000_000 + y*1_000 + z` (`dev` builds use 1).

```powershell
# 1) Stage the pinned rule set into assets (runs scripts/assets/prepare.ps1 first)
.\scripts\android\sync-rules.ps1

# 2) Cross-compile the shared Rust core into app/src/main/jniLibs
#    (requires Rust 1.97.1, Android NDK 26.1.10909125, cargo-ndk)
cargo ndk -P 26 -t arm64-v8a -t armeabi-v7a `
  -o apps/android/app/src/main/jniLibs build --release -p clashedge-ffi

# 3) Build a debug APK (from apps/android)
.\gradlew.bat :app:assembleDebug

# 4) Release-stamped build (e.g. tag v0.1.0 -> inject 0.1.0)
$env:CLASHEDGE_RELEASE_VERSION = '0.1.0'
.\gradlew.bat :app:assembleRelease
```

Prerequisites: JDK 17, Android SDK (compileSdk 34) + NDK, Rust with the
`aarch64-linux-android` / `armv7-linux-androideabi` targets, `cargo-ndk`, and a
configured `ANDROID_HOME` / `local.properties`. A release build fails early if
`libclashedge_ffi.so` is missing from `jniLibs`.

## Mihomo core wiring

The Mihomo Android core (AAR / JNI) is not a standard Maven artifact and is
built from source by `android-mihomo-aar.yml`, then packaged via
`app/libs/mihomo-core.aar`. The Android-only `mihomo/` module keeps the
integration behind the `MihomoCore` interface:

- `mihomo/MihomoCore.kt` — interface (start / stop / setMode / selectProxy).
- `MihomoCoreImpl` — reflective gomobile/JNI calls to the pinned AAR; a missing
  AAR surfaces as an explicit error instead of a fake "connected" state.

The shared Rust core (`clashedge-ffi`) is a separate library: it owns
subscription parsing and runtime-config synthesis only, never the tunnel.

## MVP scope includes

Import / refresh subscription, start / stop proxy, VpnService, Rule / Global /
Direct, node & group selection, auto-select (url-test), traffic state wiring,
basic logs, Chinese / English, light / dark.

Not (yet): Root mode, TProxy, BPF, scripting (JS/Lua), WebDAV, Sub-Store, cloud
sync, multi-core switching, complex rule editor, and remote `proxy-providers`
fetching (inline providers and top-level `proxies:` are supported; a
subscription that only declares remote providers must be imported as nodes).

<!-- AUTO-GENERATED-ARTIFACT-BASELINE:BEGIN -->
## Release 产物基线（自动生成，CI 校验一致性）

> 数据由 `scripts/ci/update-android-readme.ps1` 同步，`doc-check` job 失败即阻塞合并。
> 本块内容完全由版本号与 ABI 目标决定，不含时间戳，保证跨日期可重复生成。

| ABI | APK 命名模板 | 预期大小* | 说明 |
|-----|--------------|-----------|------|
| arm64-v8a | `ClashEdge-android-<ver>-arm64-v8a.apk` | ~90 MB | 主流真机（2020+ 手机） |
| armeabi-v7a | `ClashEdge-android-<ver>-armeabi-v7a.apk` | ~95 MB | 旧设备 / 32 位 ROM |

* 大小含 `libgojni.so`（~80 MB/ABI），实际值以 release 页面为准。
x86/x86_64（模拟器）已从 CI AAR 构建中移除（target: android/arm,android/arm64），见 `android-mihomo-aar.yml`。
Mihomo 版本：v1.19.33

### 下载
- Release 页面：https://github.com/akaspyrean/clashedge/releases
- 选择与你手机 CPU 架构匹配的 APK 安装。
- 首次安装需授予 VPN 权限（系统弹窗）。

### 构建链路
- AAR 自动构建：`android-mihomo-aar.yml`（push/PR 路径触发，`MIHOMO_VERSION` 回退 `v1.19.33`）
- Release 链：`release.yml` 自动完成 AAR 构建 -> 下载到 `app/libs/` -> `assembleRelease` -> 签名 -> 发布。
- 体积回归门禁：单 APK >110 MB 时 release workflow 失败。

### 本地验证
```pwsh
# 在 apps/android 下执行（需 JDK 17 + Android SDK + 本地 AAR）
.\gradlew.bat :app:assembleRelease
# 产物：app/build/outputs/apk/release/app-<abi>-release-unsigned.apk
```
<!-- AUTO-GENERATED-ARTIFACT-BASELINE:END -->