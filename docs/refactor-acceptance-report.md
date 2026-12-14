# ClashEdge 深度重构验收报告（阶段性）

基线：`b11f35e`（tag `baseline/m0-b11f35e`）。持续清单见仓库根 `REFACTOR_TASKS.md`。
本报告只记录**可复现的真实结果**；未验证事项明确标注，不用测试数量代替功能完成度。

## 实际完成的功能

| 领域 | 结果 |
| --- | --- |
| 订阅解析 | `clashedge-core::subscription_payload` 成为唯一入口（分享链接 / Base64 / Clash YAML + 大小与复杂度上限）；FFI 与 JNI 共用 |
| SSRF 判定 | 三份实现（Windows guards、security、validate）收敛为 `validate::is_globally_routable` 一份，补上 IPv4-mapped、`::/96`、`192.0.0.0/24` 等绕过防护 |
| 节点服务器校验 | Windows shell 委托共享核心，删除本地副本 |
| Android 业务核心 | 订阅解析、节点映射、运行时配置生成全部经 JNI 委托 Rust 核心；删除 Kotlin 解析器与重复 golden 测试 |
| 智能调度 | 原 dead code 的自适应检测间隔与更优节点建议接入 `ProbeAdvice` + Tauri 命令；健康历史模块从 0 测试到 3 测试 |
| CI/CD | `upstream-check` + `mihomo-auto-update` 合并为 `upstream-update`；修复生成文档时间戳导致的 doc-check 必然漂移 |
| 依赖精简 | 删除未使用的 `directories`、`tracing-subscriber`；迁移废弃的 `lucide-vue-next` → `@lucide/vue` |
| iOS | 新增 `apps/ios` 源码脚手架（PacketTunnelProvider、MihomoBridge、AppGroup、entitlements）与 `clashedge_ffi_*` C ABI；Rust 核心/FFI 的 `aarch64-apple-ios` 编译通过，并新增 macOS `ios-core` CI 检查 |
| 许可证 | 明确 Android/iOS 内嵌 mihomo 的 GPL-3.0 义务，标记为发布前必须确认的法律门禁 |
| 隐私 | 源码全量扫描 sentry/analytics/telemetry 等关键字：0 命中；CSP 为 `default-src 'self'`、`connect-src 'self'`；Tauri capability 仅窗口所需权限 |
| iOS C ABI | `clashedge-ffi` 导出 `clashedge_ffi_parse_subscription` / `clashedge_ffi_build_runtime_config` / `clashedge_ffi_free_string`，`aarch64-apple-ios` 编译通过 |

## 已删除的重复实现

- Android `SubscriptionParser` 的解析规则（全部 scheme、YAML、去重、保留名）→ Rust 核心
- Android `RuntimeConfigGenerator` 的配置策略（组名、规则链、YAML 转义）→ Rust 核心
- Kotlin `SubscriptionGoldenTest`、`RuntimeConfigGeneratorTest`（JVM 无法加载 Android 原生库；逻辑由 Rust 测试覆盖）
- `security::is_globally_routable`、`guards::is_globally_routable{,_v4,_v6}`、`guards::parse_host_ip`、`guards::validate_node_server`
- 两个重复的上游版本解析工作流

## 重构前后量化对比（真实测量）

| 指标 | 基线 `b11f35e` | 当前 | 说明 |
| --- | --- | --- | --- |
| `clashedge-core` 测试 | 45 | 65（ffi）/ 64（jni） | 新增解析、SSRF、移动配置测试 |
| Windows shell 测试 | 247 | 250 | 新增调度测试 |
| UI 测试 | 189 | 189 | 无退化 |
| SSRF 判定实现份数 | 3 | 1 | 且统一到更严格版本 |
| 上游版本解析工作流 | 2 | 1 | |
| `Cargo.lock` 行数 | 基线 | −195 行 | 删除未使用依赖 |
| UI dist 体积 | ≈976 KB | ≈818 KB | −16.4%；只移除了未使用的 Element Plus 注册项。Element Plus 仍约 503 KB，未达 −30% 目标 |

## 各平台真实验证结果

| 平台 | 源码 | 编译 | 运行 |
| --- | --- | --- | --- |
| Windows | ✅ | ✅ `cargo test -p clash-edge` 全绿 | ✅ 单元/集成测试真实执行 |
| Android | ✅ 核心迁移完成 | ⚠️ Rust 侧 `aarch64-linux-android` check 通过；Kotlin/Gradle 未在本机编译（无 JDK/SDK），由 CI 执行 | ❌ 未验证 |
| iOS | ✅ 脚手架 | ✅ Rust 核心 `cargo check --target aarch64-apple-ios` 通过（本机交叉检查，CI 另有 macOS job）；Swift/Xcode 工程未编译 | ❌ 未验证 |
| macOS / Linux | ✅ 同一 Tauri 工程 | ✅ CI `desktop-cross`：macos-latest 2m8s、ubuntu-latest 1m37s 通过（PR #188） | ❌ 未在真实设备运行 |

## 构建及发布结果

- 本地质量门：`scripts/ci/quality.ps1 -Fast` → **15 passed, 0 failed**（真实执行）。
- 远程：PR #186 已创建，但后续提交未能推送（GitHub 认证在本机不可用），且 `main` 受 PR + 状态检查规则保护，不能直推。
- 签名与发布：未执行（无签名凭据）。

## 尚未解决的真实外部阻塞

1. GitHub 推送认证（本机 git 无法取得凭据）。
2. Android 编译/真机验证需要 JDK 17 + Android SDK + NDK（本机无，CI 可做）。
3. iOS 工程生成、签名与运行需要 macOS + Xcode + Apple 开发者账号。
4. macOS / Linux 平台适配与验证需要对应设备/系统。
5. 移动端 UI 统一需要 Android/iOS 真机功能验证后才能删除 Compose UI。
6. 移动端 GPL-3.0 合规结论需要维护者/法务确认。
