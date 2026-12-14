# ClashEdge for Android

Lightweight / Simple / Mihomo-based Clash client for Android.

## Status: preview (in the release chain since v0.1.0)

Android ships as a **preview**: the APK is built, signed and published by the
release workflow (`android-build` job, v0.1.0 was the first tagged release to
include it). It is installable and exercises the full UI / VPN permission flow,
but the Mihomo core is still a placeholder, so it cannot proxy real traffic yet.

Current state (as of 2026-12-04):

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
- **No real Mihomo integration**: the Mihomo Android core (AAR / JNI) is a
  placeholder — the `MihomoCoreImpl` class in `mihomo/MihomoCore.kt` is a no-op
  stub and the dependency coordinate in `gradle/libs.versions.toml` is still
  commented out. The app cannot provide a real VPN.
- **Subscription parsing is covered by shared fixtures**: parsing lives in the
  pure `SubscriptionParser`, and `SubscriptionGoldenTest` runs the same
  `tests/fixtures/subscription` inputs as Windows, comparing credentials and
  transport fields. The existing path-filtered `Android CI` workflow runs these
  tests plus lint and `assembleRelease` on every Android change. The parser is
  still Kotlin (duplicated with `edge-core`); `edge-core` now cross-compiles
  for `aarch64-linux-android`, which is the prerequisite for replacing it.
- **Local build baseline (2026-12-04)**: JDK 17 + SDK 34, `assembleDebug`
  succeeds; 8 unit tests pass, 0 skipped; debug APK is 12.6 MiB.

Prerequisites before Android can leave the preview stage:

1. Reproducible build — **DONE** (pinned gradle wrapper, clean toolchain JDK 17 / compileSdk 34).
2. Release signing — **DONE** (JKS keystore via environment secrets).
3. Real Mihomo integration: pin the AAR/JNI artifact, replace the
   `MihomoCoreImpl` placeholder with real JNI calls, and verify the tunnel
   actually passes traffic.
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

# 2) Build a debug APK (from apps/android)
.\gradlew.bat :app:assembleDebug

# 3) Release-stamped build (e.g. tag v0.1.0 -> inject 0.1.0)
$env:CLASHEDGE_RELEASE_VERSION = '0.1.0'
.\gradlew.bat :app:assembleRelease
```

Prerequisites: JDK 17, Android SDK (compileSdk 34), and a configured
`ANDROID_HOME` / `local.properties`.

## Mihomo core wiring

The Mihomo Android core (AAR / JNI) is not a standard Maven artifact and must be
pinned. The Android-only `mihomo/` module keeps the integration behind the
`MihomoCore` interface:

- `mihomo/MihomoCore.kt` — interface (startTun / start / stop / setMode / selectProxy).
- the no-op stub implementation in `mihomo/MihomoCore.kt` — replace with real JNI calls to the pinned AAR.
- The dependency coordinate in `gradle/libs.versions.toml` is commented out until
  the artifact is pinned (JitPack / custom maven).

Until the AAR is wired, the app runs the state machine with a no-op core so the
VPN flow (permission → tunnel → logs → UI state) is fully testable.

## MVP scope includes

Import / refresh subscription, start / stop proxy, VpnService, Rule / Global /
Direct, node & group selection, auto-select (url-test), traffic state wiring,
basic logs, Chinese / English, light / dark.

Not (yet): Root mode, TProxy, BPF, scripting (JS/Lua), WebDAV, Sub-Store, cloud
sync, multi-core switching, complex rule editor.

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