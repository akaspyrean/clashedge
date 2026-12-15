# ClashEdge 深度重构任务清单

> 本文件为持续更新的执行清单。原始基线 `b11f35e` 冻结为 `baseline/m0-b11f35e`；
> V2.0 本轮基线 `92e9c28` 冻结为 `baseline/v2-92e9c28`。
> 状态标记：`[ ]` 待办 · `[~]` 执行中 · `[x]` 完成 · `[!]` 真实外部阻塞（不可自行解决）。

- [x] Element Plus 完全移除（shared/ui 不再依赖）：原生组件 CeButton/CeEmpty/CeConfirmDialog/CeToast/CeDropdown 取代全部 el-*；UI dist 976→417.9 KB（−57%），185 UI 测试通过，quality.ps1 19/19
- [~] #189（perf/ce-dropdown → main，auto-merge 已启用）：编译检查 desktop-cross/ios-core 与 lint-test 等待中；本地待推送提交 `a00deec`（clashedge-ffi 移动端配置命名统一）。下轮先读 CI 结果，绿则合并，然后推送 a00deec。
- [~] Android Tauri 集成：本机实测 `tauri android init --ci` 失败（Java not found in PATH / JAVA_HOME not set），需 JDK 17 + Android SDK。源码级迁移（共享 Rust 核心 + JNI）已完成；Tauri Android 工程生成须在有 JDK/SDK 的 runner 上执行。- [x] PR #192 CI 已验证：`desktop-cross (macos-latest)` 2m42s、`desktop-cross (ubuntu-latest)` 2m1s、`ios-core` 28s、`ios-tauri` 1m11s 全部通过；`android-tauri`、`lint-test`、`android-quality` 结果待出
## V2.0 本轮（继承已合并成果，只做增量）
- [x] 冻结本轮基线 `baseline/v2-92e9c28`（main `92e9c28`）
- [x] iOS 源码脚手架（PacketTunnelProvider / MihomoBridge / AppGroup / entitlements）
- [x] `clashedge-ffi` 增加 iOS C ABI（parse / build config / free）并设 `staticlib`；`cargo check --target aarch64-apple-ios` 本地通过，6 测试通过
- [x] Element Plus 未使用组件裁剪：JS 495.8→386.1 KB、CSS 171.7→117.3 KB、dist 978→818 KB（−16.4%）
- [x] 继承 main 已有的 Android Rust 化：`NativeCore.kt` + `clashedge-ffi` JNI，Kotlin 侧已无独立解析器/配置生成器
- [x] Rust crate 收敛：`clashedge-contracts` 与 `clashedge-application` 全部并入 `clashedge-core`（contracts/、capabilities.rs、config/），删除两个 crate 及 workspace 成员；调用方改为 `clashedge_core::contracts::*` / `clashedge_core::*`。core 测试 93 通过，质量门 19/19
- [x] 桌面三平台统一 Tauri 工程：`desktop-cross` CI 在 **macos-latest（2m8s）与 ubuntu-latest（1m37s）均通过** `cargo check -p clash-edge`（PR #188 run 49250872286），证明 `cfg(windows)` 门控有效；本机 Windows 质量门同时保持全绿
- [~] 平台代码 cfg 收敛：`winreg`/`windows-sys` 依赖已移入 `[target.'cfg(windows)'.dependencies]`（Windows 行为不变，`cargo check -p clash-edge` 通过）。剩余：模块级门控——`autostart.rs`（0 处 cfg）、`main.rs`、`system_proxy.rs`、`tray/events.rs`、`elevation.rs`、`process.rs`、`route_watch.rs` 的 Windows API 调用需包在 `cfg(windows)` 内并提供非 Windows 显式 unsupported 回退（`job.rs` 已完成），需 macOS/Linux CI 验证
- [ ] Android 纳入 Tauri 应用工程（需 Tauri mobile 工具链 + Android SDK）
- [x] iOS Tauri 工程生成与 Xcode 编译（macOS runner）：PR #224，`ios-tauri` 真实构建并通过 PacketTunnel 扩展链接校验
- [ ] 移动端 UI 统一；真机 VPN/后台验证通过后删除 Compose UI
- [x] 前端包管理统一为 pnpm 10.34.9：`pnpm-workspace.yaml`、`pnpm-lock.yaml`、root `package.json`（packageManager / pnpm.overrides / onlyBuiltDependencies）、`.npmrc`（shamefully-hoist 解决 pnpm 严格布局导致的重复 Vue 实例）、quality.ps1 与全部 workflow 改用 pnpm/corepack；删除 `package-lock.json`。质量门 19/19，UI 186 测试通过
- [x] 分支融合评估（以 main 为基线逐文件比对）：`refactor/mobile-config-ios` 与 main 的全部差异（pnpm 迁移、vitest dedupe、.npmrc）均已由 PR #188 分支承载，无独有有效成果；`refactor/unified-core-m1` 与当前架构冲突（将 FFI 折回 core、重复 mobile_config/jni_bridge、复活已删除的 StatusPill），按「保留更成熟实现」原则不吸收。两者待 #188 合并后删除
- [x] UI 布局组件去 Element Plus：el-container/el-aside/el-main → 原生 div/aside/main；element-plus JS 364.3→362.8 KB，CSS 103.3→102.7 KB，dist 785.5→783.3 KB（累计相对基线 −19.8%）；typecheck/186 测试/构建通过
- [x] el-input-number、el-empty 已替换（CeEmpty 本地组件）；dist 783.3→767.0 KB（累计 −21.4%）
- [ ] 下一项 UI 精简：ElSelect/ElOption 共 9 处（ExportDialog 1、AdvancedTab 4、GeneralTab 1、ProxyTab 1、TunTab 1，含 3 处 :model-value+@change 和多行属性）。必须 9 处全部替换才能移除注册并产生体积收益；部分替换无收益
- [ ] 移动端后台 VPN 生命周期与 WebView 解耦验证
- [x] 性能对照（本轮基线 `92e9c28` vs 最终版本，同环境）：同机同输入 15 次采样，中位 3041→3217µs、P95 4588→4447µs（噪声区间内，无退化）；见 `docs/benchmarks/V2_COMPARISON.md`

## M0 全面审计与基线冻结
- [x] 读取仓库规则、源码、依赖、构建配置与工作流
- [x] 冻结原始基线 `baseline/m0-b11f35e`（`b11f35ea0c756127db79303593c1a383fc63c858`）
- [x] 建立持久化任务清单（本文件）
- [x] 建立验证基线：`cargo test -p clashedge-core` 通过（44+1 测试）
- [~] UI 验证基线：重装 `node_modules` 后 `npm run typecheck`（当前缺失依赖，非代码失败）
- [x] 审计结论（见下方「审计发现」），直接转化为 M1–M8 任务

## M1 Rust 业务核心统一
- [x] 审计 Android Kotlin 业务实现与 Rust core 的能力差集（Kotlin `SubscriptionParser` 全部 scheme 已被 Rust `uri_list` 覆盖）
- [x] 修复 FFI 缺口：`clashedge_parse_subscription` 原先只解 URI list，Clash YAML 被静默丢弃；新增 `subscription_payload::parse_payload` 统一入口（URI list / Base64 / YAML + 资源上限），FFI 已接入并加测试
- [x] SSRF 判定三处重复实现收敛为一处：Windows `guards.rs`、`security.rs`、`validate.rs` 原先三份且 core 版本更弱；现统一到 `validate::is_globally_routable`（含 IPv4-mapped/::/96/192.0.0.x 绕过防护），shell 委托 core
- [x] 节点服务器预检 `validate_node_server` 统一到 core（Windows shell 删除本地副本）
- [ ] 将 Android 订阅解析/配置生成委托给 Rust core（经 FFI/JNI），删除重复 Kotlin 实现 —— core FFI 已就绪，Android 接线待工具链
- [ ] 统一数据模型、节点去重、配置生成、状态与错误类型
- [ ] 订阅处理：增量更新、失败回滚、安全关键设置保护
- [!] Android 真机构建/运行验证：环境无 Java/JDK、无 Android SDK（`ANDROID_HOME` 为空）

## M2 生命周期与稳定性
- [x] 审计现状：`MihomoState` 已含 Stopped/Starting/Running/Stopping/Recovering，Failed 以 `error:` 状态承载；Windows `core/lifecycle.rs` 已有状态转换与 Running 前置检查（无需新增形式化层级）
- [ ] 配置事务 Fetch→Parse→Validate→Prepare→Apply→Verify→Commit 与失败回滚（现有 atomic/journal 已覆盖部分，待补验证）
- [ ] 异常恢复（崩溃/端口冲突/网络切换/休眠唤醒/升级失败）与有限退避复核
- [ ] 网络恢复仅撤销自身设置，禁止未授权切直连复核

## M3 全平台 UI 统一
- [ ] 以 shared/ui 为唯一 UI，桌面/移动复用相同页面与状态接口
- [ ] 响应式布局与移动端触控优化
- [ ] 移除重复 Android Compose UI（依赖 FFI 迁移完成）
- [ ] 减少不必要的字体/图标/动画/第三方 UI 依赖
- [!] iOS/Android 真机 UI 验证：无设备、无对应工具链

## M4 全平台与 Mihomo 集成
- [ ] Windows：便携运行、系统代理、TUN、网络恢复（可在本环境验证构建）
- [ ] Android：VpnService、前台服务、真实 Mihomo 集成（当前 AAR/JNI 为占位）
- [ ] macOS/Linux：平台适配（本环境为 Windows，无法真实验证）
- [ ] iOS：Network Extension / Packet Tunnel（无 macOS/Xcode/签名，外部阻塞）
- [!] 各平台真机验证：缺设备、SDK、签名凭据

## M5 智能调度与性能优化
- [x] 审计：Mihomo 原生 health-check / URL-Test / 策略组已被复用；`patrol.rs` 巡检间隔 120s 且零探测流量
- [x] 将原先 dead code 的 `suggest_better_node`（切换阈值 + 20% 改进门限）与 `recommended_probe_interval`（稳定 300s / 正常 120s / 异常 30s / 新节点 60s）接入 `ProbeAdvice` 与 Tauri 命令 `get_node_probe_advice`
- [x] 为健康历史/智能调度新增 3 个回归测试（此前该文件 0 测试）；`cargo test -p clash-edge`：250 通过
- [ ] 将建议接入 UI 自动探测与切换入口
- [ ] 关键路径性能对照（需 M0 基线工具与同环境测量）

## M6 安全、隐私与极致轻量化
- [ ] 依赖/网络请求/凭据/控制接口/Capabilities/IPC/日志/更新来源审计
- [ ] 最小权限、安全默认、本地控制接口认证、可信更新签名验证
- [ ] 凭据安全存储、脱敏、DNS 泄漏/代理循环/绕行防护
- [x] SSRF 重复/弱实现收敛（见 M1）；新增 IPv4-mapped、::/96、192.0.0.0/24 绕过回归测试
- [x] 移除已确认未使用的依赖 `directories`、`tracing-subscriber`（cargo unused_dependencies 验证）
- [x] 迁移已废弃的 `lucide-vue-next@1.0.0` → 官方维护的 `@lucide/vue@1.91.0`（typecheck/build/189 测试通过）
- [ ] 死代码/重复资源/无效依赖清理；统一版本与默认配置
- [ ] 核实 Mihomo 集成与分发的许可证义务

## M7 构建、发布与更新自动化
- [x] 合并 `upstream-check.yml` + `mihomo-auto-update.yml` → `upstream-update.yml`：上游版本解析只做一次，驱动桌面 pin 提醒与 Android AAR 自动重建；保留 `android-mihomo-aar.yml`（真实独立职责：可复用构建）、`ci.yml`、`release.yml`、`publish-mihomo-core.yml`（独立发布职责）
- [x] 全部 workflow YAML 语法校验通过（7 → 6 个文件；不以数量为硬指标）
- [ ] 统一工具链、依赖锁定、构建参数、平台矩阵、缓存、产物命名、校验、签名、发布
- [ ] Mihomo 自动更新与兼容性验证、规则/第三方资源更新
- [!] 自动签名与发布：无签名凭据/发布权限（须标记未签名/未发布）

## M8 最终验收
- [ ] 功能验收（无退化、单一 UI/核心、无虚假状态、可恢复）
- [ ] 性能对照（相对 M0 基线，同环境）
- [ ] 精简用户/开发说明与最终验收报告

## 审计发现（M0 输出，直接驱动上述任务）
1. **架构现状**：Rust workspace 已有 `clashedge-core`（订阅解析/归一化/校验/安全）、`clashedge-contracts`（IPC 契约）、`clashedge-application`（能力接口/配置合成），Windows shell 经 path 依赖消费三者——统一核心骨架已存在。
2. **重复业务实现**：Android `SubscriptionParser.kt`(22KB)、`ProxyCoordinator.kt`(9.7KB)、`RuntimeConfigGenerator.kt`(10.6KB)、`ProfileRepository.kt`(7.6KB)、`ProxyModels.kt`、`AppConfigStore.kt`、`SubscriptionRepository.kt` 构成第二套业务核心，与 Rust core 重复。
3. **重复 UI**：Android 完整 Jetpack Compose UI（`ui/*Screen.kt`、theme、ViewModel）与 shared/ui 重复。
4. **Windows shell 仍重**：`apps/windows/src-tauri/src` 约 700KB Rust，core/commands/util/geodata/proxy/update 等模块仍含大量本可下沉的业务逻辑。
5. **CI/CD 重复**：7 个 workflow，职责与 M7 目标（3 个）存在合并空间。
6. **资源**：shared/ui 内置 JetBrains Mono 字体两枚（约 43KB）与 `element-plus.ts`，存在轻量化空间。
7. **环境限制**：Windows 环境有 Rust 1.100.1、Node 26.13.0；无 Java/Android SDK/macOS/iOS/签名凭据。iOS/Android/macOS 真机验证为真实外部阻塞，不伪造结果。

## 验证基线（真实结果）
- 基线 commit `b11f35e`，tag `baseline/m0-b11f35e`
- `cargo test -p clashedge-core --features ffi`：59 通过（基线 45）
- `cargo test -p clash-edge`：247 通过 / 1 忽略
- `cargo check -p clash-edge --all-targets`：通过
- `npm run typecheck`：通过；`npm test`：30 文件 / 189 测试通过
- UI dist 总大小：约 976 KB（重构前）→ 978 KB（lucide 迁移后，差异可忽略；element-plus 仍占约 667 KB 未处理）

## 执行日志
- M0：冻结基线、建立清单、完成审计；重装 UI 依赖后确认 typecheck/189 测试通过。
- M1：统一订阅解析入口 + FFI YAML 支持；SSRF 三处实现收敛为一处（安全增强）。
- M6：删除未使用依赖、迁移废弃图标库；typecheck/build/测试全绿。
- M1/Android、M2–M5、M7–M8：仍未完成，按下方清单继续推进；平台验证类项目受工具链限制标记外部阻塞。

## 接续状态（2026-12-15）

> 状态口径：TODO / IN_PROGRESS / WAITING_CI / WAITING_EXTERNAL / DONE。
> 只记录真实证据；未实际构建或真机运行的项目不得标 DONE。

### DONE（已合并且经 CI 验证）
- #208 Android 以 Tauri 应用为发布端，删除 Compose。
- #211 崩溃熔断半开重试。
- #212 `get_status` 真实内核就绪 + 代理链路健康缓存。
- #213 Android VPN 接线（VpnService、非 Windows TCP 控制器、换网恢复）。
- #214 自适应节点探测调度。
- #215 网络看门狗空闲零探测 + 恢复失败限频重启。
- #216 内核假死重启。
- #217 iOS VPN 桥 + 移动端统一命令路径（`ios-tauri`/`android-tauri` 均通过）。
- #218 多订阅统一节点池与跨订阅节点去重。
- #219 Android VPN 前台服务改为 `specialUse`。
- #220 订阅地址去重。
- #221 健康历史按统一节点池共享。

### WAITING_CI
- （无）

### TODO（核心能力）
- 场景分流接入 UI 自动探测/切换入口（运行时已按场景生成独立 url-test 组）。
- 订阅流量实时再平衡（已按 userinfo 权重排序节点来源；逐连接分配需控制器流量计数）。
- 配置备份恢复的端到端 UI 验收（命令与界面已接好，待真实环境点验）。
- 局域网代理共享：`allow-lan` + bind 地址已有 UI 与运行时支持，需实测验收（第二台设备）。

### 已完成（`feat/ipv6-adaptation` / PR #225，CI 全绿）
- [x] DNS / IPv4 / IPv6 自适应：`Ipv6Support` 探测（无包 UDP 路由查询，零探测流量）；无 IPv6 路由时关闭运行时 IPv6 开关并剔除 IPv6 字面量 DNS（含 URL/带端口形态），有 IPv6 时完全尊重用户设置；core 3 项 IPv6 测试通过。
- [x] 性能对照（同机同输入，见 `docs/benchmarks/V2_COMPARISON.md`）。
- [x] 本分支 CI：PR #225 全部检查通过（lint-test、ios-tauri、android-tauri、desktop-cross、build）。

### 已完成（`refactor/remove-profile-failover`，未合并）
- [x] 移除 #218 后失效的旧单订阅主备切换：统一节点池后切换 active profile 不再改变节点池，故删除 failover 状态机、命令、巡检分支、托盘标记与 UI 入口（净减约 1150 行）。`cargo test -p clash-edge` 273 通过，`cargo test -p clashedge-core` 117 通过，UI typecheck + 192 测试通过，fmt/clippy 干净。

### 本轮已完成（`feat/ios-mihomo-core` / PR #224，CI run 49500553454 全绿）
- iOS（模拟器级验证完成）：Go C ABI 包装复用 Android 同一 Mihomo 实现；XCFramework（device + arm64 模拟器）在 macOS runner 真实构建；PacketTunnel app-extension 注入生成工程并在模拟器编译链接成功；`nm`/`otool` 校验 appex 导出 `clashedge_mihomo_start` 且链接 `NetworkExtension`。`ios-tauri` 11m20s。
- 多订阅内容去重与解析结果复用：`subscription_payload::parse_payloads` 按内容共享一次解析（`Arc`），`spawn::runtime_config_yaml` 已接入；core 与 shell 回归测试通过。
- 场景分流：运行时为「人工智能」「影音视听」各生成独立、`lazy` 的 url-test 子组并置于组首，避免共享单一自动优选；含命名冲突与零节点回归测试。
- 订阅流量分配基础：`quota` 模块解析 `Subscription-Userinfo` 并计算相对权重；节点池来源按剩余流量排序（过期/耗尽置底），含归一化与排序测试。逐连接再平衡仍待控制器流量计数。
- 分应用代理：共享配置 `per-app`（模式 + 包名，core 归一化/`AppRoute`）、VPN 插件（Rust/Kotlin）allowed/disallowed 列表、Android `VpnService.Builder` 应用与持久化、设置页入口。`android-tauri` 9m15s 真实构建通过（第二轮含自排除修正）。
- 备份恢复：core 版本化备份格式（订阅文件 + 设置 + 启用集合，含路径穿越/大小/重复名校验）、Rust 导出/选择/恢复命令（事务式替换并可回滚）、设置页入口；core 与 shell 测试通过。
- 验证：`cargo test -p clashedge-core` 117 通过；`cargo test -p clash-edge` 279 通过 / 1 忽略；UI typecheck + 192 vitest 通过；CI `lint-test`、`build`、`desktop-cross`（macOS/Linux）、`mihomo-aar` 全绿。

### iOS（模拟器构建已验证；签名/真机 WAITING_EXTERNAL）
已完成：
- `crates/tauri-plugin-vpn/ios` Swift 包（`NETunnelProviderManager` 启停/状态）。
- Rust `ios_plugin_binding!(init_plugin_vpn)` + `register_ios_plugin`。
- `build.rs` `.ios_path("ios")`、iOS 目标 `tauri/wry` 依赖。
- `ios-tauri` 在 macos-latest 上真实编译并通过。
- `apps/ios/PacketTunnel` 从 `providerConfiguration` 读取 config/home。

剩余：
1. [x] 注入 `gen/apple/project.yml`：`scripts/ios/inject_packet_tunnel.py`（结构性、幂等；本地 fixture 验证目标/依赖/entitlements 合并）。
2. [x] 构建 Mihomo iOS 静态库：`packaging/ios/mihomo-wrapper`（复用 Android Go 实现，仅导出 C ABI）+ `build-mihomo-xcframework.sh`（device + arm64 模拟器）；macOS CI 真实编译通过。
3. [x] Swift 与 Mihomo 的真实链接与调用链：`MihomoBridge.swift` 已声明 start/stop/version/is-running，CI 构建后用 `nm`/`otool` 校验符号与 NetworkExtension 链接通过。
4. [x] App Group / entitlements 注入（脚本合并，不覆盖既有键）；[!] 签名与 provisioning profile 缺凭据 → WAITING_EXTERNAL。

### WAITING_EXTERNAL
- Apple 开发者签名与 provisioning profile。
- 五平台真机运行验收。
- 24 小时零人工干预、后台资源与功耗基线测量。
