# 轻量化与智能代理优化任务清单

> 基线：`main`（2026-12）。本清单随每个可验证改动更新；未验证的条目不得标记为完成。
> 每项记录改动、验证方式和证据来源，避免把“编译通过”当作“运行验证”。

## 验收口径

- 性能数据必须可复现：同一设备、系统、订阅规模与网络条件，记录命令与原始输出。
- 编译通过、模拟器通过、真机通过分别记录，不互相替代。
- 五平台指 Windows、macOS、Linux、Android、iOS；无签名/无真机时记录缺失证据，继续其他平台。
- 不以删除有效功能、降低安全性或减少必要验证换取指标。

## 已完成

| 编号 | 项目 | 改动 | 验证 |
|---|---|---|---|
| L-01 | 后台网络轮询 | 桌面网络 watchdog 从固定 30s 全量探测改为指数退避（30→300s）；只有路由指纹变化、系统唤醒或无路由时才执行含 DNS 的完整探测 | `route_watch` 单元测试；稳定网络下不再每 30s 解析 DNS |
| L-02 | 节点巡检定频 | patrol 在节点池健康时从 120s 逐步退避到 600s；控制器不可达时改为 30s 快速确认 | `patrol` 单元测试 |
| L-03 | 订阅刷新并发 | `refresh_all_subscriptions` 原先先 spawn 全部任务、再按 3 个一组 await，实际并未限制并发；改为 spawn 前获取信号量许可，最多 3 个并发请求 | `subscription` 模块 13 项测试；fmt/clippy |
| L-04 | 订阅生效不再重启内核 | 激活 Profile（含 6h 订阅刷新）从 `core.restart()` 改为运行中优先 `reload_config()` 热重载，失败才回退重启；避免更新订阅时中断全部连接 | `clash-edge` 编译 + clippy（运行时验证需真机） |
| L-05 | 节点切换滞后 | 网络记忆选点增加 10% 比率阈值：挑战者必须明显优于当前节点才切换，探测噪声不再导致来回切换 | `node_health` 单测（保留当前节点 / 明显更优时切换） |

| K-01 | 内核治理：候选分支 PR | `hybrid-update-mihomo-core` 的 `pin-android-aar` 不再直接推送 `main`（分支保护曾拒绝该推送并跳过 AAR 构建）；改为固定候选分支 `mihomo/android-pin` → `build-aar` 预验证（cache-scope: pr）→ 单一候选 PR（幂等更新）→ 失败 issue 查重 | 工作流逻辑核查 + 提交 `fa7dced`；PR 触发 CI 需维护者推空提交（PR body 已说明） |

## 审计发现（已核实）

| 领域 | 现状 | 结论 |
|---|---|---|
| 前端 | `apps/client/dist` 32 个文件约 419 KB；字体为 woff2 小文件 | 包体不是主要瓶颈，无需为“减包”做无收益重构 |
| 仓库大文件 | 最大为 `icon.icns` 326 KB | 无历史垃圾资产 |
| 节点健康 | 已有有界历史（每节点 50 会话、最多 500 节点）、网络记忆 TTL、自适应建议间隔 | 已有能力优先复用，不再重复建设 |
| 内核托管 | `supervisor` 已有熔断冷却与退避；`patrol` 有挂起内核重启阈值与冷却 | 已具备自愈骨架，后续只补事件源 |
| WebView | 隐藏一段时间后销毁主 WebView 释放内存 | 已实现，需长时间运行验证泄漏 |
| 日志流 | 单行 1 MB、总缓冲 4 MB、批量 32 条、重连退避 2→30s | 已有界，无需改动 |
| 节点探测 | `probe_node_health` 已用 `tokio::join!` 并发探测三个端点 | 已实现，无需改动 |
| 节点池去重 | 指纹 + `HashMap`/`HashSet`，线性复杂度 | 已实现，无需改动 |
| 代理组 | `build_runtime_config` 已做规则去重、节点池去重 | 已优化，不再重复 |
| DNS / TUN | TUN 已配置 `dns-hijack`（any:53 + tcp）、`auto-route`；IPv6 按宿主能力自适应；系统代理故障时指针仍指向本地端口（失败关闭，不直连） | 静态审计未发现泄漏路径；IPv6 字面地址绕过、DNS 回退等需真机抓包验证 |


| K-02 | CI 分类器与合并门禁 | `scripts/ci/*.test.ts` 44 项全部通过；`classify-changes` 对 `packaging/*/mihomo-wrapper/` 触发 `mihomo` 标志与 Android 真品构建；`mihomo-aar` 作业契合 `android_product` | `node --test scripts/ci/*.test.ts` 全绿 |
| K-03 | 内核完整性校验 | `integrity.rs` 编译期嵌入 `assets.lock.json`，运行时 SHA-256 校验，不匹配拒绝运行；macOS/Linux 无桌面核心资产明确报错而非静默错配 | `cargo test -p clashedge-core` 102 项全绿（含 integrity 单测） |
| K-04 | 退出/自愈骨架 | `cleanup_on_exit` 恢复系统代理 + TUN 关闭 + 所有权校验的进程清杀；`supervisor` circuit breaker + 退避 + 健康检查；`apply_proxy_mode`/`activate_profile` 优先 `reload_config` 热重载，失败才回滚重启 | 代码核查（环境缺 MinGW，壳层 lib 无法编译；核心 crate 已绿） |
| K-05 | 安全渠道 | `SECURITY.md` 指向 GitHub 私有漏洞报告（Security tab）+ 邮件；email 为示例占位符，建议替换为真实可用地址 | 文档核查 |

## 基准测量（clashedge-bench）

命令（release 构建，单次运行；P50/P95 需要重复采样）：

```bash
# 2 节点官方 fixture
Get-Content tests/fixtures/subscription/01_basic_ss_vmess.yaml -Raw \
  | cargo run -q --release -p clashedge-bench --bin clashedge-bench

# 1000 节点合成订阅（111 KB）
```

| 输入 | 节点 | 输出 | total | payload_parse | build_runtime | serialize | merge_rules |
|---|---:|---:|---:|---:|---:|---:|---:|
| fixture 01（347 B） | 2 | 2.9 KB | 761 µs | 233 µs | 131 µs | 122 µs | 242 µs |
| 合成 1000 节点（111 KB） | 1000 | 173 KB | 15 119 µs | 9 074 µs | 2 181 µs | 3 304 µs | 170 µs |

结论：订阅→运行时配置管线在 1000 节点规模约 15 ms，解析与序列化是主要成本；对冷启动目标而言不是主要瓶颈，后续优化应优先测量完整应用（WebView + Mihomo）而不是在这里做无收益微优化。

| K-06 | 智能选点（P4） | 网络记忆（30 天 TTL、按网络指纹隔离、≤500 节点/≤50 会话、自动清理）+ 10% 切换迟滞 + 多数可用性门槛；前端 `useAdaptiveProbe`（30s 下限、按年龄调度）+`useNodeRetest`（并发去重）+`select` 手动优先；无 AI 模型、无额外运行时 | `node_health.rs` 代码核查；`cargo test -p clashedge-core` 全绿 |

| K-07 | 前端质量门（P3 基线） | `pnpm typecheck` 通过；vitest 30 文件 195 用例全绿；`vite build` 1.17s 生成 dist 32 文件约 419 KB（与 docs 审计一致，非包体瓶颈） | 实测通过 |
| K-08 | i18n 键（P5） | `common.confirm`/`common.cancel` 存在于 en-US.yaml 与 zh-CN.yaml；vitest 的 intlify 提示为 jsdom harness artifact（backend 短接口未模拟），非生产缺陷 | 测试未失败，生产键存在 |
| K-09 | 设计 Token 单一真源（P6） | `design/generated/native-tokens.json` 明确标注由 `design/tokens.json` 通过 `scripts/tokens/build.ts` 生成，do not edit | 文件头注释 + build.ts 核查 |
| K-10 | 状态语义准确性（P5） | `CoreStatus`：Stopped/Starting/Running/Stopping/Error/Recovering，区分“核心运行”与“网络连接正常”，支撑准确 UI 状态 | manager.rs 代码核查 |
| K-11 | Cargo.lock 重复依赖（P6） | 35 个名多版本，均为 tauri 生态的 semver 不兼容传递依赖（如 windows-sys 多版本）；机械合并会破坏构建，保持不动 | Cargo.lock 核查（KEEP） |

| K-12 | 工程收敛：文档与实现一致（P6） | 工具链已移除 PowerShell（baed6e3），但注释仍引用已删除的 scripts/windows/*.ps1、scripts/ci/quality.ps1；已修正 manual-release-clashedge.yml 两处注释与 .cargo/config.toml，全库零 .ps1 残留 | grep 全库 .ps1：0 个文件 |

## 待办（按预期收益排序）

| 编号 | 项目 | 目标 | 状态 |
|---|---|---|---|
| T-01 | 空闲 CPU/内存基线测量 | 采集应用 + Mihomo + WebView 的空闲 CPU、分项内存与进程树，建立前后对照 | 部分完成：新增 `scripts/bench/measure-process-tree.ps1` 并实测内存；当前进程二进制不是已确认的 `origin/main` 构建，CPU 采样与受控场景仍待完成 |
| T-02 | 启动链路审计 | 找出 setup 阶段串行 I/O，延迟非关键初始化 | 部分完成：已逐段核对源码；同步配置/代理恢复为安全关键步骤，其他耗时工作已异步调度；CoreManager 仍同步解析节点历史。缺少当前源码壳层运行基准，暂不改动初始化顺序 |
| T-03 | 探测并发与切换滞后 | 节点探测并发上限、切换阈值与冷却；复用已有健康历史 | 部分完成（L-05 切换阈值；并发上限已有） |
| T-04 | 订阅增量刷新 | 内容去重、失败保留旧配置、单订阅隔离 | 审计中 |
| T-05 | 日志/缓存/临时文件有界与清理 | 确认所有队列、日志、历史都有上限 | 节点历史已完成：读取上限 16 MiB，最多额外读取 1 字节识别超限；超限历史保留原文件并忽略，正常数据可重载。5 项定向测试全绿；其他历史/缓存仍待审计 |
| T-06 | 发行包体积基线 | 用 release 构建记录 Windows/macOS/Linux/Android/iOS 产物大小 | 未开始（需完整构建） |
| T-07 | 移动端耗电 | 后台探测退避、随网络/电量/休眠调整 | 未开始（真实设备） |
| T-08 | 长期运行 | 24h / 72h / 168h 内存与 CPU 观察 | 未开始 |
| T-09 | 五平台构建矩阵 | Windows/macOS/Linux/Android/iOS 编译与模拟器结果 | 部分（CI 平台作业） |
| T-10 | DNS/IPv6/TUN 泄漏测试 | 代理故障时不直连、正常直连规则不受影响 | 静态审计完成；抓包验证待真机 |

## 测量记录

| 日期 | 项目 | 方法 | 结果 |
|---|---|---|---|
| 2026-12-26 | 代码/订阅管线基线 | `cargo run --release -q -p clashedge-bench --bin bench-baseline -- --quick --label origin-main --out-dir build/optimization`；origin/main `6b4b1d3a5ae9c1f4c13b90968cc8719c811e43ed`，Windows x64，Intel64 Family 6 Model 197 Stepping 2，14 逻辑处理器；20 次、预热 2 次 | 基准报告：403 个 tracked 文件、3,104,199 B tracked 内容、66,267 行、59,343 非空行；订阅管线 P50 5.619 ms、P95 10.067 ms。原始 JSON 在本地忽略目录 `build/optimization/baseline-6b4b1d3-origin-main.json`；这不是完整应用启动或内存基线 |
| 2026-12-26 | 运行中进程树资源初采样 | `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/bench/measure-process-tree.ps1 -RootProcessId 12376 -SampleSeconds 30`；Windows CIM 父子 PID + 创建时间归属 | 9 个进程：ClashEdge 1、WebView2 6、Mihomo 1、conhost 1；最终工作集合计 518.36 MiB、私有提交合计 626.05 MiB；30 秒累计 CPU 2 秒，即 6.67% 单逻辑核，来自 Mihomo。应用版本 1.1.0，SHA-256 `74656EAD6694C53D8D62D595994E27465811F2E2F14A692EA3E2F302D09516FC`，不是已确认的基线构建且负载未受控；工作集加总可能重复共享页，私有提交不等于私有工作集。原始 JSON 位于本地忽略目录 `build/optimization/process-tree.json`，仅作线索，不作为正式前后对照 |
| 2026-12-26 | 启动链路源码审计 | 追踪 `lib.rs::run` 的 Tauri `setup` 同步段、后台任务及 `CoreManager::new` 调用链 | 同步路径：数据目录解析、`ConfigManager::init`、代理 journal 恢复、`CoreManager::new`（含节点健康历史加载）、托盘与隐藏主窗口创建。autostart 修复、网络 watchdog、核心启动/重试、临时文件清理、订阅刷新、规则更新、巡检、更新检查均已异步调度或延后。配置/journal 顺序涉及安全恢复，不擅自移出；现有日志只有 setup 总耗时，需按阶段测量后再决定优化。GNU host 首次构建因缺少 `dlltool.exe` 失败；随后使用已安装的 MSVC toolchain 成功构建，但未启动应用，尚无当前源码运行时数据 |
| 2026-12-26 | 节点历史输入上限 | `NodeHealthHistory::load` 使用 `File::take(16 MiB + 1)` 后再反序列化；超限返回默认内存状态并保留磁盘原文件 | 正常历史重载及超限历史保护回归测试通过；MSVC 桌面壳全量 lib 单测 287 通过、1 项需隔离真实 Mihomo/网络而忽略；MSVC clippy 全绿。测试命令：`cargo +1.97.1-x86_64-pc-windows-msvc test -p clash-edge --lib` |
| 2026-12-26 | 当前源码 Windows 构建 | Visual Studio 2026 BuildTools 环境 + Rust `1.97.1-x86_64-pc-windows-msvc`：`cargo +1.97.1-x86_64-pc-windows-msvc build --target x86_64-pc-windows-msvc -p clash-edge --bin ClashEdge` | 当前分支 `optimize/system-baseline` 的桌面二进制构建成功；未启动该二进制，以免碰触现有用户代理/系统代理状态，真实运行基准仍待隔离配置场景 |
| 2026-12-17 | 前端产物体积 | `apps/client/dist` 文件求和 | 约 419 KB / 32 文件 |
| 2026-12-17 | 仓库最大文件 | `git ls-files` + 文件大小排序 | `icon.icns` 326 KB |
