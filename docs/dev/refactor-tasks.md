# ClashEdge 深度重构任务清单

> 本文件为持续更新的执行清单。原始基线 `b11f35e` 冻结为 `baseline/m0-b11f35e`；
> V2.0 本轮基线 `92e9c28` 冻结为 `baseline/v2-92e9c28`。
> 状态标记：`[ ]` 待办 · `[~]` 执行中 · `[x]` 完成 · `[!]` 真实外部阻塞（不可自行解决）。

- [x] Element Plus 完全移除（shared/ui 不再依赖）：原生组件 CeButton/CeEmpty/CeConfirmDialog/CeToast/CeDropdown 取代全部 el-*；UI dist 976→417.9 KB（−57%），185 UI 测试通过，quality.ps1 19/19
- [x] #189 / #190（perf/ce-dropdown、移动端配置命名统一）：已合入 main。
- [x] Android Tauri 集成：Tauri Android 工程在 CI（JDK 17 + Android SDK/NDK）真实生成并构建 APK/AAB（`android-tauri`，PR #224/#225/#226）。
## V2.0 本轮（继承已合并成果，只做增量）
- [x] 冻结本轮基线 `baseline/v2-92e9c28`（main `92e9c28`）
- [x] iOS 源码脚手架（PacketTunnelProvider / MihomoBridge / AppGroup / entitlements）
- [x] `clashedge-ffi` 增加 iOS C ABI（parse / build config / free）并设 `staticlib`；`cargo check --target aarch64-apple-ios` 本地通过，6 测试通过
- [x] Element Plus 未使用组件裁剪：JS 495.8→386.1 KB、CSS 171.7→117.3 KB、dist 978→818 KB（−16.4%）
- [x] 继承 main 已有的 Android Rust 化：`NativeCore.kt` + `clashedge-ffi` JNI，Kotlin 侧已无独立解析器/配置生成器
- [x] Rust crate 收敛：`clashedge-contracts` 与 `clashedge-application` 全部并入 `clashedge-core`（contracts/、capabilities.rs、config/），删除两个 crate 及 workspace 成员；调用方改为 `clashedge_core::contracts::*` / `clashedge_core::*`。core 测试 93 通过，质量门 19/19
- [x] 2026-12 复核修正：`clashedge-ffi` 在 #208 删除 `NativeCore.kt` 后已无任何调用方，crate 与 CI 检查已删除；未消费的 IPC 契约模块、能力 trait 与 ts-rs 生成绑定也已删除。下方 R02.03 / R03.02 的“已接入”结论作废。
- [x] 桌面三平台统一 Tauri 工程：`desktop-cross` CI 在 **macos-latest（2m8s）与 ubuntu-latest（1m37s）均通过** `cargo check -p clash-edge`（PR #188 run 49250872286），证明 `cfg(windows)` 门控有效；本机 Windows 质量门同时保持全绿
- [~] 平台代码 cfg 收敛：`winreg`/`windows-sys` 依赖已移入 `[target.'cfg(windows)'.dependencies]`（Windows 行为不变，`cargo check -p clash-edge` 通过）。剩余：模块级门控——`autostart.rs`（0 处 cfg）、`main.rs`、`system_proxy.rs`、`tray/events.rs`、`elevation.rs`、`process.rs`、`route_watch.rs` 的 Windows API 调用需包在 `cfg(windows)` 内并提供非 Windows 显式 unsupported 回退（`job.rs` 已完成），需 macOS/Linux CI 验证
- [ ] Android 纳入 Tauri 应用工程（需 Tauri mobile 工具链 + Android SDK）
- [x] iOS Tauri 工程生成与 Xcode 编译（macOS runner）：PR #224，`ios-tauri` 真实构建并通过 PacketTunnel 扩展链接校验
- [x] 移动端 UI 统一：`shared/ui` 为唯一 UI，Compose UI 已删除（#208）；[!] 真机 VPN/后台验证需设备。
- [x] 前端包管理统一为 pnpm 10.34.9：`pnpm-workspace.yaml`、`pnpm-lock.yaml`、root `package.json`（packageManager / pnpm.overrides / onlyBuiltDependencies）、`.npmrc`（shamefully-hoist 解决 pnpm 严格布局导致的重复 Vue 实例）、quality.ps1 与全部 workflow 改用 pnpm/corepack；删除 `package-lock.json`。质量门 19/19，UI 186 测试通过
- [x] 分支融合评估（以 main 为基线逐文件比对）：`refactor/mobile-config-ios` 与 main 的全部差异（pnpm 迁移、vitest dedupe、.npmrc）均已由 PR #188 分支承载，无独有有效成果；`refactor/unified-core-m1` 与当前架构冲突（将 FFI 折回 core、重复 mobile_config/jni_bridge、复活已删除的 StatusPill），按「保留更成熟实现」原则不吸收。两者待 #188 合并后删除
- [x] UI 布局组件去 Element Plus：el-container/el-aside/el-main → 原生 div/aside/main；element-plus JS 364.3→362.8 KB，CSS 103.3→102.7 KB，dist 785.5→783.3 KB（累计相对基线 −19.8%）；typecheck/186 测试/构建通过
- [x] el-input-number、el-empty 已替换（CeEmpty 本地组件）；dist 783.3→767.0 KB（累计 −21.4%）
- [x] ElSelect/ElOption 等剩余 Element Plus 组件：已随“Element Plus 完全移除”全部替换（当前源码 0 处 el-*）。
- [!] 移动端后台 VPN 生命周期与 WebView 解耦验证：需真机。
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
- [x] 统一数据模型、节点去重、配置生成、状态与错误类型（`clashedge-core::contracts` + `node_pool`）
- [x] 订阅处理：增量更新（ETag/Last-Modified/304）、失败回滚（事务式替换 + 激活回滚）、安全关键设置保护（订阅白名单只透传 proxies）
- [!] Android 真机构建/运行验证：环境无 Java/JDK、无 Android SDK（`ANDROID_HOME` 为空）

## M2 生命周期与稳定性
- [x] 审计现状：`MihomoState` 已含 Stopped/Starting/Running/Stopping/Recovering，Failed 以 `error:` 状态承载；Windows `core/lifecycle.rs` 已有状态转换与 Running 前置检查（无需新增形式化层级）
- [~] 配置事务 Fetch→Parse→Validate→Prepare→Apply→Verify→Commit 与失败回滚：atomic/journal/降级保护已覆盖；本轮补了损坏订阅隔离、备份恢复回滚测试
- [~] 异常恢复（崩溃/端口冲突/网络切换/休眠唤醒/升级失败）与有限退避复核：崩溃熔断、假死重启、换网恢复、端口预检已有测试；休眠唤醒需真实环境
- [x] 网络恢复仅撤销自身设置，禁止未授权切直连复核：代理所有权 journal 测试覆盖（只在精确匹配自有状态时释放）

## M3 全平台 UI 统一
- [x] 以 shared/ui 为唯一 UI，桌面/移动复用相同页面与状态接口
- [~] 响应式布局与移动端触控优化（样式已响应式；真机触控体验需设备验证）
- [x] 移除重复 Android Compose UI（#208）
- [x] 减少不必要的字体/图标/动画/第三方 UI 依赖（Element Plus 完全移除，UI dist 425.6 KB）
- [!] iOS/Android 真机 UI 验证：无设备、无对应工具链

## M4 全平台与 Mihomo 集成
- [~] Windows：便携运行、系统代理、TUN、网络恢复（构建与测试通过；真实 TUN/网络需运行环境）
- [x] Android：VpnService、前台服务、真实 Mihomo 集成（AAR 打包进 APK 并由 CI 校验；运行需真机）
- [~] macOS/Linux：平台适配（CI 真实构建 APP/DMG、DEB/AppImage；运行未验证）
- [~] iOS：Network Extension / Packet Tunnel（模拟器构建与链接验证通过；签名/真机外部阻塞）
- [!] 各平台真机验证：缺设备、SDK、签名凭据

## M5 智能调度与性能优化
- [x] 审计：Mihomo 原生 health-check / URL-Test / 策略组已被复用；`patrol.rs` 巡检间隔 120s 且零探测流量
- [x] 将原先 dead code 的 `suggest_better_node`（切换阈值 + 20% 改进门限）与 `recommended_probe_interval`（稳定 300s / 正常 120s / 异常 30s / 新节点 60s）接入 `ProbeAdvice` 与 Tauri 命令 `get_node_probe_advice`
- [x] 为健康历史/智能调度新增 3 个回归测试（此前该文件 0 测试）；`cargo test -p clash-edge`：250 通过
- [x] 将建议接入 UI 自动探测与切换入口（`ProxiesView` 的 `useAdaptiveProbe` 按后端建议间隔探测当前节点）
- [x] 关键路径性能对照（同机 92e9c28 vs 当前，见 `docs/benchmarks/V2_COMPARISON.md`）

## M6 安全、隐私与极致轻量化
- [ ] 依赖/网络请求/凭据/控制接口/Capabilities/IPC/日志/更新来源审计
- [x] 最小权限、安全默认、本地控制接口认证、可信更新签名验证（控制器 secret + minisign manifest 校验）
- [~] 凭据安全存储、脱敏、DNS 泄漏/代理循环/绕行防护（secret 脱敏、SSRF/DNS 防护已有；订阅节点凭据仍为明文文件，与既有产品行为一致）
- [x] SSRF 重复/弱实现收敛（见 M1）；新增 IPv4-mapped、::/96、192.0.0.0/24 绕过回归测试
- [x] 移除已确认未使用的依赖 `directories`、`tracing-subscriber`（cargo unused_dependencies 验证）
- [x] 迁移已废弃的 `lucide-vue-next@1.0.0` → 官方维护的 `@lucide/vue@1.91.0`（typecheck/build/189 测试通过）
- [x] 死代码/重复资源/无效依赖清理；统一版本与默认配置（workspace 依赖统一为 `workspace = true`；删除旧 failover ~1150 行）
- [x] 核实 Mihomo 集成与分发的许可证义务：`docs/legal/THIRD_PARTY_NOTICES.md` 已如实记录静态链接事实与 GPL-3.0 义务；合规结论需维护者/法务确认（WAITING_EXTERNAL）

## M7 构建、发布与更新自动化
- [x] 合并上游检查与 Mihomo 自动更新职责：当前为 `hybrid-update-mihomo-core.yml`（版本解析一次，驱动桌面 pin 提醒与 Android AAR 重建）、`hybrid-build-mihomo-aar.yml`（可复用构建）、`auto-validate-clashedge.yml`、`manual-release-clashedge.yml`（内核随应用发布同步更新，无独立内核发布通道）
- [x] 全部 workflow YAML 语法校验通过
- [x] 统一工具链、依赖锁定、构建参数、平台矩阵、缓存、产物命名、校验：release 工作流已统一 pnpm 10.34.9 / Node 22 / Rust 1.97.1，桌面 + Android 矩阵与产物校验齐全；签名/发布见下
- [~] Mihomo 自动更新与兼容性验证、规则/第三方资源更新（自动更新工作流已就绪；兼容性由每次构建验证）
- [!] 自动签名与发布：无签名凭据/发布权限（须标记未签名/未发布）

## M8 最终验收
- [~] 功能验收（无退化、单一 UI/核心、无虚假状态、可恢复）：架构与构建验收已完成；真机运行项外部阻塞，见 `docs/dev/refactor-acceptance-report.md`
- [x] 性能对照（相对本轮基线，同环境）：`docs/benchmarks/V2_COMPARISON.md`
- [x] 精简用户/开发说明与最终验收报告：`docs/dev/refactor-acceptance-report.md` 已更新

## 审计发现（M0 输出，直接驱动上述任务）
1. **架构现状**：Rust workspace 已有 `clashedge-core`（订阅解析/归一化/校验/安全）、`clashedge-contracts`（IPC 契约）、`clashedge-application`（能力接口/配置合成），Windows shell 经 path 依赖消费三者——统一核心骨架已存在。
2. **重复业务实现**：Android `SubscriptionParser.kt`(22KB)、`ProxyCoordinator.kt`(9.7KB)、`RuntimeConfigGenerator.kt`(10.6KB)、`ProfileRepository.kt`(7.6KB)、`ProxyModels.kt`、`AppConfigStore.kt`、`SubscriptionRepository.kt` 构成第二套业务核心，与 Rust core 重复。
3. **重复 UI**：Android 完整 Jetpack Compose UI（`ui/*Screen.kt`、theme、ViewModel）与 shared/ui 重复。
4. **Windows shell 仍重**：`apps/client/src-tauri/src` 约 700KB Rust，core/commands/util/geodata/proxy/update 等模块仍含大量本可下沉的业务逻辑。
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

### 已完成（`feat/design-tokens-v3` / PR #228，CI 全绿并合入）
- [x] 品牌色 `#2465F0` → `#3568D4`（hover `#2C59BC`、press `#244BA3`；浅色 soft `#EDF2FC`、深色 soft `#1A2945`、深色 accent 文字 `#7099F5`、反色文字 `#FFFFFF`），全部定义在 Token 数据源。
- [x] 三层 Token 架构：`primitive` → `semantic`（global/light/dark/native）→ `component`；生成器做引用完整性、循环引用、浅/深键一致性与 WCAG AA 对比度守卫。
- [x] 单一生成器扩展为真实产物：`tokens.css`、`tokens.generated.ts`、`design_tokens.rs`、Android `ce_tokens.xml`；`--check` 覆盖全部。
- [x] 原生窗口/标题栏主题：Rust 窗口初始底色与原生主题来自生成 Token；主题切换命令同步 `set_background_color` + `set_theme`。
- [x] 托盘图标浅/深任务栏配色纳入 native Token。
- [x] Element Plus 兼容 CSS 全部删除（`styles.css` 652→325 行，0 处 `--el-*`/`.el-*`）；`theme.ts` 不再维护 EP dark class。
- [x] 共享 UI 组件继续只消费 `--ce-*`；UI dist 425.6 → 412.1 KB（基线 976 KB，−57.8%）。
- [x] 文档：`docs/design-system.md` 升级 v3；已删除过时的 `AI_DEV_INSTRUCTIONS.md` 及其在 `docs/index.md`、`docs/design-system.md` 中的引用。
- [x] 本分支 CI：PR #228 全部检查通过。

### 进行中（`feat/mobile-design-tokens`，未合并）
- [x] 移动端启动视觉接入 Token：生成器新增 `design/generated/native-tokens.json`；`scripts/tokens/apply-native.py` 在 CI 生成的工程上写入 iOS `LaunchBackground` colorset + storyboard 引用、Android `ce_launch_background`（values / values-night）与启动主题项；本地 fixture 验证幂等。
- [ ] 本分支 CI。

### 新指令轮次（GPL-3.0 / 零遥测 / 闭环）状态
- [x] 许可证统一 GPL-3.0：`LICENSE` 全文、Cargo/npm 元数据、README 徽章、`docs/legal/THIRD_PARTY_NOTICES.md`（分支 `chore/gpl-3.0`）。
- [x] 遥测审计：自有源码、依赖清单、移动端原生代码与打包资源全量扫描；真实遥测代码 0、SDK 0、自动上传 0（命中仅为 Win32 `PROCESSENTRY32W` 与广告规则域名）。
- [x] 注释去冗余：275 个源码文件移除 4,441 处非必要注释（源码净减约 4,775 行），保留 1,302 处必要注释（版权/许可、`# Safety`/lint 指令、反常规设置、魔数与 Win32 常量说明）；生成文件、第三方许可证与文档保持不变。Rust 测试 128 项、前端 195 项、typecheck/clippy/token/颜色检查全绿。
- [~] 移动端启动屏 Token 化：PR #231（CI 中）。
- [~] PR 闭环：#229（规则资产名）、#230（逐连接流量）CI 重跑中。
- [ ] 五平台可执行运行验证（Windows 本机可做；macOS/Linux/Android/iOS 模拟器需 CI 或可用运行环境）。
- [ ] 24 小时资源基线：需持续运行环境实际执行并记录，不得以短时测试冒充。
- [ ] 签名与发布：复用现有工作流；缺证书/账号的环节保留外部阻塞。
- WAITING_EXTERNAL 仅保留：物理设备、签名凭据、App Store 条款法律判断、可持续 24h 运行环境。

### 已完成（`refactor/remove-profile-failover` / PR #226，CI 全绿并合入）
- [x] 移除 #218 后失效的旧单订阅主备切换：统一节点池后切换 active profile 不再改变节点池，故删除 failover 状态机、命令、巡检分支、托盘标记与 UI 入口（净减约 1150 行）。

### 已完成（`feat/quota-allocation-and-verification` / PR #227，CI 全绿并合入）
- [x] 流量分配（可用部分）：`quota::usable_sources` 在至少一个订阅仍有流量时排除耗尽/过期的来源；全部耗尽时保留全部（避免节点池清零）；含 core 与 shell 测试。
- [x] 场景分流 UI 入口：已接线（`ProxiesView` 自适应探测，见 M5）。
- [x] 备份恢复 UI 验收：`AdvancedTab.spec.ts` 覆盖导出、确认后导入、取消不导入；UI 30 文件 / 195 测试通过。
- [x] 配置事务/异常恢复补充验证：损坏订阅隔离（不影响其它订阅）、备份恢复失败回滚（文件与启用集合）。

### 进行中（`feat/traffic-ledger`，未合并）
- [x] 逐连接流量记账：`quota::TrafficLedger` 按 mihomo 连接累计计数的增量归因到节点，`get_connections` 追加 `nodeTrafficDelta` / `nodeTrafficTotal`（会话累计，已关闭连接已计入的字节保留）；core 11 项 quota 测试、shell 2 项连接测试。真正的加权再平衡仍受 mihomo 无权重策略组限制。
- [~] 本分支 CI：首轮 `ios-tauri` / `desktop-cross (macos)` 被 runner 取消（非代码失败），推新提交重跑。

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
- `apps/client/ios/PacketTunnel` 从 `providerConfiguration` 读取 config/home。

剩余：
1. [x] 注入 `gen/apple/project.yml`：`scripts/ios/inject_packet_tunnel.py`（结构性、幂等；本地 fixture 验证目标/依赖/entitlements 合并）。
2. [x] 构建 Mihomo iOS 静态库：`packaging/ios/mihomo-wrapper`（复用 Android Go 实现，仅导出 C ABI）+ `build-mihomo-xcframework.sh`（device + arm64 模拟器）；macOS CI 真实编译通过。
3. [x] Swift 与 Mihomo 的真实链接与调用链：`MihomoBridge.swift` 已声明 start/stop/version/is-running，CI 构建后用 `nm`/`otool` 校验符号与 NetworkExtension 链接通过。
4. [x] App Group / entitlements 注入（脚本合并，不覆盖既有键）；[!] 签名与 provisioning profile 缺凭据 → WAITING_EXTERNAL。

### WAITING_EXTERNAL
- Apple 开发者签名与 provisioning profile。
- 五平台真机运行验收。
- 24 小时零人工干预、后台资源与功耗基线测量。

---

## 历史台账归并（原 `TASKS.md`，第二轮 b11f35e 基线）

> `TASKS.md` 曾是与本文件并行的第二套任务台账（29 PENDING / 5 PARTIAL / 7 DEFERRED / 2 BLOCKED）。
> 为避免重复治理，其全部条目已按最终去向归并到本文件，原文件删除。**本文件是仓库唯一有效任务台账**。
> 口径：`[x]` 已有完成证据（见 M0-M8 / 接续状态 / docs）；`[~]` 部分完成、继续跟踪；`[!]` 真实外部阻塞；`[-]` 已被后续架构变更取消（注明原因）。

| 原任务 | 简述 | 去向 | 依据 |
| --- | --- | --- | --- |
| R00.01/02 | 审计 + 测量入口 | [x] | 归档于 `docs/audit/`；baseline 结果在 `tests/baseline/results/` |
| R01.01 | Windows 功能回归（实机运行） | [!] | 本机无 MSVC linker，无法链接/运行 Tauri 二进制 |
| R01.02 | Windows 启动与资源优化 | [x] | M5 性能对照 + 看门狗空闲零探测 |
| R01.03 | Windows 事件驱动（替换轮询） | [~] | 空闲零探测已做；完全事件驱动未实现，继续跟踪 |
| R01.04 | 长时间运行 1h/24h/72h | [!] | 需持续运行环境，见 WAITING_EXTERNAL |
| R02.01/02 | 业务逻辑集中 + 统一契约 | [x] | contracts/application 并入 core；未消费的 IPC 契约与 ts-rs 生成已删除 |
| R02.03 | FFI 接入 Android | [x] | `clashedge-ffi` JNI + Kotlin 重复实现删除 |
| R03.01 | Android Mihomo 实接入 | [~] | AAR 打包并经 CI 校验；真机 VPN 流量 [!] |
| R03.02 | Android 共享 Rust 核心 | [x] | `NativeCore.kt` 调用共享 core |
| R03.03 | Android 共享 UI | [x] | Compose 已删除（#208），`shared/ui` 唯一 UI |
| R03.04 | Android 体积优化 | [~] | 无独立实测，继续跟踪 |
| R03.05 | Android 验收 | [!] | 无 SDK/真机 |
| R04.01 | 全量精简 | [x] | 孤立文件/陈旧 lockfile 清理 |
| R04.02 | 规则及配置效率 | [~] | 规则资产 URL 修复（#229）；其余继续跟踪 |
| R04.03 | 并发及 I/O 优化 | [x] | JNI 解析信封只回传 node_count+warnings |
| R04.04 | 发布产物优化 | [x] | UI dist −57.8%，便携模板 12.97 MB（无重复内核） |
| R05.01-05 | 智能调度（检测/自适应/切换/诊断/验证） | [x] | M5 全部接入并有回归测试 |
| R06.01 | 生命周期 | [x] | supervisor 退避 2/4/8/16/32s + 熔断 |
| R06.02 | 配置事务 | [~] | 事务与回滚已实现；端到端 UI 验收待环境 |
| R06.03 | 网络恢复 | [x] | 网络看门狗 + 只释放自有代理状态 |
| R06.04 | 故障注入 | [~] | 崩溃/假死/端口冲突已有测试；其余继续跟踪 |
| R07.01 | 网络通信审计 | [x] | SSRF 三处实现收敛为一处 + 绕过防护回归 |
| R07.02 | 凭据保护 | [~] | secret 脱敏已有；订阅节点凭据明文沿用既有产品行为 |
| R07.03 | 安全更新 | [x] | minisign manifest 校验 |
| R07.04 | 网络安全验证 | [!] | 需真实运行环境 |
| R07.05 | 供应链及权限 | [x] | cargo deny + 最小权限 |
| R08.01-03 | macOS/Linux 适配与验证 | [~] | CI 真实构建通过；运行 [!] 无本地环境 |
| R09.01 | 单一可信数据源 | [x] | 核心统一 + 配置权威源在 core |
| R09.02 | 硬编码治理 | [x] | 三层 Design Token（#228），视觉硬编码 0 |
| R09.03 | UI 一致性 | [x] | 单一 `shared/ui` |
| R10.01 | 按变更执行 | [x] | CI `dorny/paths-filter` 变更检测 |
| R10.02 | 构建效率 | [x] | 统一 pnpm 10.34.9 / Node 22 / Rust 1.97.1 |
| R10.03 | 自动更新 | [x] | hybrid 更新工作流 |
| R10.04 | 自动故障反馈 | [-] | **取消**：与"零遥测"要求冲突；改为本地诊断日志，不上传 |
| R10.05 | 发布 | [~] | 工作流就绪；签名/发布 [!] 缺凭据 |
| R11.01 | 对标技术吸收 | [~] | 贯穿进行，无独立终点 |
| R12.01-04 | 量化/基线对比/验收报告/产品验收 | [x] | `docs/benchmarks/V2_COMPARISON.md`、`docs/dev/refactor-acceptance-report.md`；产品实机验收 [!] |

### 最终收敛轮次（2026-12-16，基线 `a0eee88`，分支 `feat/final-convergence`）

> 状态口径同上；本轮只记录真实变更与本地实测，发行实跑/真机项不冒充通过。

- [x] 基线核实：`origin/main` = `a0eee88`；本地旧分支 `fix/ios-cgo-directives` 的 4 个提交与其最终树完全相同（PR #235 已合入），无独有成果，已从最新 main 重新起支，不重复开发。
- [x] P0.1 签名与发行解耦：更新公钥/签名密钥/Android Keystore 均为可选；无更新密钥时不发布清单，客户端以空公钥拒绝未验签清单并手动下载；Android 无长期 Keystore 时发布 `-unsigned` APK 且不宣称覆盖升级；tag 与草稿移至全部构建/签名/验证通过之后（修复“先建不可变 tag”的不一致）。
- [x] P0.2 五平台发行闭环：`publish` 现统一发布 Windows ZIP、Android APK/AAB、macOS DMG、Linux AppImage/DEB、iOS 未签名模拟器 app + 工程产物；新增 `ios-build-unsigned`（best-effort，失败不阻塞其他平台）；未签名 iOS 产物不冒充 IPA。
- [x] P2.3 统一校验：`release-helper` 新增 `sha256sums`/`verify-sha256sums` 与 3 项单测；`validate-release` 改为校验单一 `SHA256SUMS`（覆盖全部产物、拒绝不安全文件名）；移除逐产物 `.sha256` 上传；attestation 改为 glob + 条件清单。
- [x] P1.3 Element Plus 残留清理：删除 PrefRow `.el-input`、ProfileCard `.el-dropdown-menu__item` 两处死规则，Vite element-plus 分包、Vitest element-plus inline 配置及 4 处历史注释。剩余 `el-*` 仅用于断言“无 Element Plus”的回归测试（有实际用途，保留）。
- [x] P2.2 文档收敛：重写原本仅 1 行的 `docs/build-release.md`；`SECURITY.md` / `docs/packaging/portable-layout.md` 改为统一 SHA256SUMS 口径；`docs/index.md` 修复失效链接与过时版本表。
- [x] 本地实测：core 125、shell 281（+1 ignored）、tools 3（新增）、UI 195 通过；typecheck / fmt / clippy / tokens/product `--check` / check-ui-colors / UI build 全绿；工作流 YAML 解析通过、59 个 run 块 `bash -n` 通过；UI dist 412 KB。
- [x] CI 实测（PR #236，run 49586481357）：`changes` / `lint-test`(3m29s) / `ios-core`(28s) / `desktop-cross` macOS(5m1s) 与 Linux(4m21s) / `build`(2m39s) / `android-tauri`(14m19s) / `ios-tauri`(9m31s) 全部通过；Mihomo 相关作业按路径过滤跳过。PR 已 squash 合入 main，最终 main SHA `7101c8b6482f57b6086603732c019caf4f319d6a`。
- [x] 发布流水线实跑（用户为 PAT 增加 `actions:write` 后）：最终 run `49624450491` 全绿，五平台产物与统一 `SHA256SUMS` 已发布。期间按根因依次修复：1 MiB 栈缓冲溢出（`prepare-assets` exit 127，也会影响 SHA256SUMS）；Maven 429 有界重试；`--root .` 被误当开发机路径导致可重定位扫描误报；ABI 分包产物递归定位；签名后删除 `-unsigned` 中间产物使验签 glob 只匹配已签名文件。
- [x] 真实发行：`v0.1.6-beta.2`（Beta / 预发布），Release https://github.com/akaspyrean/clashedge/releases/tag/v0.1.6-beta.2 ，13 个资产；`SHA256SUMS` 覆盖 12 个最终产物，本地下载后逐项校验 12/12 通过。最终 main SHA `5d42276f876bb1563a26350765cec0cf895e6d78`。
- [x] 签名解耦实测：更新密钥与 Android 长期 Keystore 均已配置，本次同时发布了签名更新清单（`.minisig` 客户端验签通过）、Authenticode 可选签名与固定密钥签名的 Android APK/AAB；缺凭据时的降级路径已在代码中保留但未实测。
- WAITING_EXTERNAL 不变：物理设备、Apple 签名与 provisioning、24h 资源基线、GPL 静态链接合规法律判断。
