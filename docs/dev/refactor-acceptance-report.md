# ClashEdge 深度重构验收报告

基线：`b11f35e`（tag `baseline/m0-b11f35e`）；V2 本轮基线 `92e9c28`
（tag `baseline/v2-92e9c28`）。持续清单见 `docs/dev/refactor-tasks.md`。

本报告只记录**可复现的真实结果**：命令、CI 运行或明确的外部阻塞。
单元测试数量不代表功能完成度，模拟器/桌面构建也不代表真机可用。

## 实际完成的功能

| 领域 | 结果 |
| --- | --- |
| 订阅解析 | `clashedge-core::subscription_payload` 是唯一入口（分享链接 / Base64 / Clash YAML + 大小与复杂度上限）；FFI 与 JNI 共用；多订阅内容按字节去重只解析一次 |
| SSRF 判定 | 三份实现收敛为 `validate::is_globally_routable` 一份，补上 IPv4-mapped、`::/96`、`192.0.0.0/24` 等绕过防护 |
| 节点服务器校验 | Windows shell 委托共享核心，删除本地副本 |
| 统一节点池 | 多订阅合并、跨订阅节点指纹去重、健康历史按池节点共享、网络环境记忆 |
| 运行时配置 | 单一生成器：场景独立 `lazy` url-test 组、流量配额权重排序、耗尽订阅排除、无 IPv6 路由时自适应关闭 |
| Android 业务核心 | 订阅解析、节点映射、运行时配置生成全部经 JNI 委托 Rust 核心 |
| 移动端 UI | Tauri Android 应用以 `shared/ui` 为唯一 UI，Compose UI 已删除 |
| VPN 平台层 | Android `VpnService`（前台服务、分应用代理）、iOS PacketTunnel + NETunnelProviderManager 桥 |
| iOS Mihomo | 与 Android 共用的 Go 核心经 C ABI 静态链接进 PacketTunnel 扩展；XCFramework 在 macOS CI 真实构建 |
| 备份恢复 | 版本化备份（订阅文件 + 设置 + 启用集合）、导出/恢复命令、设置页入口、失败回滚 |
| 配置事务 | 校验 → 磁盘优先持久化 → 运行时重写 → 热重载/重启 → 副作用同步 → 失败回滚；代理所有权 journal |
| 智能调度 | 自适应探测间隔与建议接入 `ProbeAdvice`；页面按建议间隔探测当前节点；Mihomo 原生 url-test 负责组内优选 |
| CI/CD | 上游版本解析合一；桌面双平台、Android、iOS、Mihomo AAR 均在 CI 真实构建 |
| 依赖与体积 | 删除未使用依赖；前端 UI dist ≈976 KB → 425.6 KB（−56%） |
| 许可证 | 已如实记录 mihomo GPL-3.0 的两种集成方式（Windows 独立进程 / Android、iOS 静态链接）；法律结论待维护者确认 |

## 已删除的重复实现

- Android `SubscriptionParser` / `RuntimeConfigGenerator` 的解析与配置策略 → Rust 核心
- `security::is_globally_routable`、`guards::is_globally_routable{,_v4,_v6}`、`guards::validate_node_server`
- 两个重复的上游版本解析工作流
- 旧单订阅主备切换（failover）状态机、命令、巡检分支、托盘标记与 UI（统一节点池后失效，净减约 1150 行）
- `clashedge-contracts` / `clashedge-application` 两个 crate（并入 `clashedge-core`）

## 重构前后量化对比（真实测量，同一台 Windows 机器）

| 指标 | 基线 `b11f35e` | V2 基线 `92e9c28` | 当前 |
| --- | ---: | ---: | ---: |
| `clashedge-core` 测试 | 45 | - | 121 |
| Windows shell 测试 | 247 | - | 273（+1 ignored） |
| UI 测试 | 189 | - | 195 |
| UI dist 体积 | ≈976 KB | - | 425.6 KB |
| 订阅管线总耗时中位数 | - | 3041 µs | 3217 µs（P95 4588 → 4447 µs，噪声区间内） |

管线对照的完整数据与复现方式见 `docs/benchmarks/V2_COMPARISON.md`。
快捷模式、单机、合成输入，不作为发布性能承诺。

## 各平台真实验证结果

| 平台 | 源码 | 编译 | 运行 |
| --- | --- | --- | --- |
| Windows | ✅ | ✅ 本地 `cargo test -p clash-edge` / clippy / fmt 全绿 | ⚠️ 仅单元/集成测试；GUI 与内核真实网络未在本轮启动 |
| Android | ✅ | ✅ CI `android-tauri`：Tauri Android 工程 + APK/AAB（aarch64、armv7）真实构建（PR #224/#225/#226） | ❌ 未验证（无真机） |
| iOS | ✅ | ✅ CI `ios-tauri`：Mihomo XCFramework 构建、PacketTunnel 扩展注入、模拟器编译链接、`nm`/`otool` 校验（PR #224/#225/#226） | ❌ 未验证（模拟器不跑真实隧道；无设备/签名） |
| macOS / Linux | ✅ | ✅ CI `desktop-cross`：macOS APP/DMG、Linux DEB/AppImage 真实构建 | ❌ 未在真实系统运行 |

## 构建及发布结果

- 本地质量门：`cargo test`（core 121 / shell 273）、`clippy -D warnings`、`fmt --check`、
  `pnpm typecheck`、`pnpm test`（195）、`pnpm run build` 全部通过。
- 远程：PR #224（iOS + 五项能力）、#225（IPv6 自适应）、#226（删除旧 failover）
  的 CI 全部通过并已合入 `main`。
- 签名与发布：未执行（无签名凭据）；发布工作流已统一 pnpm / Rust 1.97.1 / Node 22
  与平台矩阵，等待凭据。

## 尚未解决的真实外部阻塞

1. Apple 开发者签名与 provisioning profile（iOS 真机/发布）。
2. 五平台真机运行验收（Android/iOS/macOS/Linux/Windows 真实网络与 TUN）。
3. 24 小时零人工干预、后台资源与功耗基线。
4. 局域网代理共享需要第二台设备实测。
5. mihomo（GPL-3.0）静态链接分发的合规结论需要维护者/法务确认。

## 验收结论

- **已达成**：单一 UI / 单一 Rust 业务核心 / 单一 Mihomo 实现；桌面、Android、
  iOS（模拟器）与 Mihomo 核心的真实构建；备份恢复；配置事务与回滚；
  性能对照；安全边界（SSRF、控制器密钥脱敏、代理所有权 journal）。
- **未达成（外部阻塞）**：真机运行、签名发布、24 小时资源基线、
  GPL 合规结论。以上不得以 CI 构建成功替代，故本报告不宣称最终验收完成。

## 最终收敛轮次（2026-12-16，基线 `a0eee88`）

本轮在最新 main 上做发行收尾与残留清理，不重复已验收工作。

| 领域 | 本轮实际结果 |
| --- | --- |
| 签名解耦 | Authenticode / Developer ID / 公证 / Apple 签名全部可选；更新签名密钥与 Android Keystore 缺失时不失败，分别退化为“无更新清单 + 手动下载”和明确标记 `-unsigned`（不宣称覆盖升级）。tag/草稿仅在全部验证通过后创建 |
| 五平台发行 | 单一 `publish` 作业发布 Windows ZIP、Android APK/AAB、macOS DMG、Linux AppImage/DEB、iOS 未签名模拟器 app + 工程产物；iOS 构建为 best-effort，不阻塞其他平台；未签名 iOS 产物不冒充 IPA |
| 统一校验 | 单一 `SHA256SUMS` 覆盖全部最终产物，在所有构建/签名后生成；`release-helper` 3 项新增单测通过；attestation 由硬编码清单改为 glob + 条件清单 |
| 残留清理 | 删除 2 处 Element Plus 死 CSS 规则、2 处构建配置、4 处历史注释；剩余 `el-*` 仅为“无 Element Plus”回归断言 |
| 文档 | 修复 1 行残缺的 `build-release.md`，更新校验与平台状态口径 |

### 本轮本地实测（基线 `a0eee88` → 工作树）

| 指标 | 实测 |
| --- | --- |
| 测试 | core 125、shell 281（+1 ignored）、tools 3（新增）、UI 195 全通过 |
| 静态门 | typecheck / fmt / clippy(-D warnings) / tokens+product `--check` / check-ui-colors / UI build 全绿 |
| 工作流 | YAML 解析通过；59 个 `run` 块 `bash -n` 通过 |
| UI dist | 412 KB（与基线同量级，死规则删除无可测体积变化） |

### 真实发行结果（run `49624450491`，最终 main `5d42276`）

- Release：https://github.com/akaspyrean/clashedge/releases/tag/v0.1.6-beta.2 （Beta / 预发布）。
- 13 个资产：Windows 便携 ZIP、Android 2 APK + 2 AAB（固定 Keystore 签名）、macOS DMG、Linux AppImage + DEB、iOS 未签名模拟器 app + 工程产物、`portable-manifest.json` + `.minisig`（客户端验签通过）、`SHA256SUMS`。
- `SHA256SUMS` 覆盖 12 个最终产物；全部下载后本地逐项重算 SHA256，12/12 与清单一致。
- 发布流水线暴露并修复的真实根因：栈上 1 MiB 哈希缓冲溢出、Maven 429 限流、`--root .` 误报可重定位失败、ABI 分包产物路径、签名后残留 `-unsigned` 中间产物。修复分别经 PR #237 / #238 / #239 验证合入。

### 本轮未验证（不得宣称通过）

- 冷启动/空闲内存/空闲 CPU/后台唤醒/节点恢复耗时/连接成功率/吞吐量/发行包体积/CI 耗时前后对比：无 24h 持续运行环境，未做实测，不估算。
- 真机运行、Apple 签名与设备 IPA、GPL 静态链接合规法律判断：真实外部阻塞，状态不变。
- 无凭据降级路径（跳过更新签名 / Android 未签名发布）：代码已实现并经本地校验，但未在真实缺凭据环境实测。
