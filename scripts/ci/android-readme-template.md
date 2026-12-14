## Release 产物基线（自动生成，CI 校验一致性）

> 数据由 `scripts/ci/update-android-readme.ps1` 同步，`doc-check` job 失败即阻塞合并。
> 本块内容完全由版本号与 ABI 目标决定，不含时间戳，保证跨日期可重复生成。

| ABI | APK 命名模板 | 预期大小* | 说明 |
|-----|--------------|-----------|------|
| arm64-v8a | `ClashEdge-android-<ver>-arm64-v8a.apk` | ~90 MB | 主流真机（2020+ 手机） |
| armeabi-v7a | `ClashEdge-android-<ver>-armeabi-v7a.apk` | ~95 MB | 旧设备 / 32 位 ROM |

* 大小含 `libgojni.so`（~80 MB/ABI），实际值以 release 页面为准。
x86/x86_64（模拟器）已从 CI AAR 构建中移除（target: __TARGETS__），见 `android-mihomo-aar.yml`。
Mihomo 版本：__MIHOMO_VERSION__

### 下载
- Release 页面：https://github.com/akaspyrean/clashedge/releases
- 选择与你手机 CPU 架构匹配的 APK 安装。
- 首次安装需授予 VPN 权限（系统弹窗）。

### 构建链路
- AAR 自动构建：`android-mihomo-aar.yml`（push/PR 路径触发，`MIHOMO_VERSION` 回退 `__MIHOMO_VERSION__`）
- Release 链：`release.yml` 自动完成 AAR 构建 -> 下载到 `app/libs/` -> `assembleRelease` -> 签名 -> 发布。
- 体积回归门禁：单 APK >110 MB 时 release workflow 失败。

### 本地验证
```pwsh
# 在 apps/android 下执行（需 JDK 17 + Android SDK + 本地 AAR）
.\gradlew.bat :app:assembleRelease
# 产物：app/build/outputs/apk/release/app-<abi>-release-unsigned.apk
```