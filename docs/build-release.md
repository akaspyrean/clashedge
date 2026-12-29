# 构建与发行

ClashEdge 只有一个公共 UI、一个 Rust 业务核心、一个版本来源（git tag）和一个 Mihomo 版本来源。
本页只说明实际可用的构建与发行入口；架构见 `architecture.md`，设计体系见 `design-system.md`。

## 本地构建

| 平台 | 必要条件 | 命令 |
|---|---|---|
| Windows | Rust（见根目录 `rust-toolchain.toml`）、Node 22 + pnpm 10.34.9、Visual Studio 2022 17.8+（MSVC / Windows SDK） | `pnpm install --frozen-lockfile` → `pnpm --filter clash-edge build` → `cargo build --release -p clash-edge-launcher -p clashedge-tools` |
| macOS | Xcode、macOS SDK、Node 22 + pnpm | `pnpm exec tauri build --bundles app,dmg` |
| Linux | WebKit2GTK 4.1、libappindicator、librsvg、patchelf、GTK3 | `pnpm exec tauri build --bundles deb,appimage` |
| Android | JDK 17、Android SDK/NDK、Rust Android target | `pnpm exec tauri android init --ci` → `pnpm exec tauri android build --apk --aab --split-per-abi --target aarch64 armv7` |
| iOS | macOS + Xcode、Rust Apple targets、Go 1.26 | `pnpm exec tauri ios init --ci` → 注入 PacketTunnel → `pnpm exec tauri ios build --debug --target aarch64-sim --ci` |

## CI 验证

`.github/workflows/auto-validate-clashedge.yml` 分四层执行，普通 PR 只运行变更影响范围内的必要检查：

1. **变更影响分析**：`scripts/ci/classify-changes.ts` 基于 git diff（含重命名、删除）判定受影响的模块与平台；
   未知路径、分析失败或改动 CI 自身时自动升级为全量验证。
2. **质量检查**：与平台无关的 Rust、TypeScript、Vue 检查在 Linux 上并行执行；Windows Runner 只承担必须依赖
   Windows 的 MSVC 壳层、启动器与恢复测试。依赖审计是独立作业，不再串行等待其它检查。
3. **平台验证**：仅验证实际受影响的平台（Windows shell、macOS/Linux 桌面编译、iOS、Android、
   Mihomo AAR/XCFramework）。普通 PR 不生成 DMG/AppImage/DEB 等发行包；完整打包由打包配置变更、
   定时全量任务与正式发行执行。
4. **合并门禁**：`validate-merge` 是唯一必需检查。必要作业失败、取消、超时或缺失都会阻止合并；
   只有变更分析明确判定不需要的作业才允许跳过。

每周定时任务与手动触发执行五平台全量验证；正式发行仍走 `manual-release-clashedge.yml`。

## 发行流程

唯一入口是 `.github/workflows/manual-release-clashedge.yml` 的手动触发，填写一个 tag：

- 正式版：`vX.Y.Z`
- Beta：`vX.Y.Z-beta.N`

不存在 RC、Alpha、Nightly 渠道。发布版本由 tag 决定，`publish` 作业在全部构建与验证通过后才创建 tag，
失败不会留下不可变 tag 阻塞重试。流程为：源码验证 → 版本锁定 → 五平台构建 → 必要平台签名 →
产物验证 → 统一 SHA256SUMS → GitHub Releases。所有产物对应同一提交与锁定的 Mihomo 版本。

### Mihomo 内核与 ClashEdge 发布同步

Mihomo 只随 ClashEdge 发布同步更新，不提供应用内独立内核更新通道（关于页没有内核更新入口，
仓库也没有独立的内核发布通道）。内核更新带来的不确定性由以下边界隔离：

- **显式锁定**：桌面端内核的版本 / URL / SHA256 由 `assets.lock.json` 锁定，Android/iOS 由
  `packaging/*/mihomo-wrapper/go.mod` 锁定。升级是一次显式提交，随下一个 ClashEdge 版本发布，
  不像独立通道那样可以在任意时刻改变运行中的版本。
- **构建期校验**：`prepare-assets` 下载后校验压缩包 SHA256 与解压后内核 SHA256，任一不符即
  构建失败，绝不使用未验证的二进制。
- **运行期校验**：启动内核前按内嵌的 `assets.lock.json` 再次校验内核 SHA256；被替换、损坏或
  篡改的 sidecar 会被拒绝，不会被执行。
- **更新期隔离**：内核与应用处于同一个更新包，由启动器原子替换；journal + 备份保证更新失败
  或被中断时可回滚，`Data/`（配置、订阅、日志）与 `App/` 分离，内核更新不触碰用户数据。
- **移动端**：AAR/XCFramework 由固定版本的 Mihomo 源码构建并随应用打包，不存在运行时替换。

### 发行矩阵

| 平台 | 产物 |
|---|---|
| Windows | `ClashEdge-desktop-<ver>-win64.zip`（便携，x64；ARM64 视 Rust/Tauri 能力） |
| macOS | `ClashEdge-desktop-<ver>-macos.dmg`（Ad-hoc 签名，无需 Developer ID） |
| Linux | `ClashEdge-desktop-<ver>-linux.AppImage`、`.deb` |
| Android | `ClashEdge-android-<ver>-<abi>.apk` / `.aab`（arm64-v8a、armeabi-v7a） |
| iOS | `ClashEdge-ios-<ver>-simulator.zip`、`ClashEdge-ios-<ver>-project.zip`（未签名，无 IPA/设备归档） |

命名模板、Android ABI 列表与 Gradle 产物前缀映射唯一维护在 `packaging/release-assets.json`；Rust 打包/清单工具与发行工作流都从该文件派生文件名，CI 门禁 `scripts/ci/check-release-assets.ts` 禁止工作流手写产物名。具体架构以 Mihomo、Tauri、系统依赖与实际构建能力为准。

### 签名策略

商业签名与版本成熟度完全解耦，缺少凭据不会使发行失败：

- Windows Authenticode、macOS Developer ID/公证、Apple 签名：可选，缺凭据时跳过。
- macOS Ad-hoc：按系统要求由工具链执行。
- Android：仅当配置了长期固定的 Keystore（`ANDROID_KEYSTORE_*`）时签名，以保证同渠道覆盖升级；
  未配置时 APK 保留 `-unsigned` 名称，明确不宣称覆盖升级能力。CI 从不重新生成密钥。
- 自动更新：仅在配置了可信更新密钥（`TAURI_SIGNING_PRIVATE_KEY`）时生成并签署 `portable-manifest.json`；
  无密钥时不发布更新清单，客户端拒绝未验签清单，用户手动下载。SHA256 不替代更新签名验证。

### 校验

每次发行的全部最终产物由单个 `SHA256SUMS` 覆盖，在所有构建与签名步骤完成后生成：

```bash
sha256sum -c SHA256SUMS
```

SHA256 只用于完整性校验，不代表数字签名或发布者身份验证。发布产物还带有 GitHub 构建来源证明。
