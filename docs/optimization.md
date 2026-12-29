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
| T-01 | 空闲 CPU/内存基线测量 | 采集应用 + Mihomo + WebView 的空闲 CPU、分项内存与进程树，建立前后对照 | 完成当前 Windows 隔离基线：当前源码 debug 构建，独立 Tauri identifier / 数据 / WebView2 目录，系统代理/TUN/自动更新关闭；Mihomo 与控制器就绪后静置 30s 采样。10 进程，WS 530.29 MiB、private commit 287.06 MiB、CPU 1s（3.33% 单核）；启动后自启动项及系统代理注册表不变，退出无残留。原始数据 `build/optimization/isolated-process-tree-healthy.json`（本地忽略目录）；受控启动配置 `build/optimization/isolated-tauri.json`（本地忽略目录）。仅为本机单次基线，不代表跨机器或统计分布 |
| T-02 | 启动链路审计 | 找出 setup 阶段串行 I/O，延迟非关键初始化 | 源码审计完成；当前隔离运行日志确认 setup 2.73s，Mihomo 在 setup 完成后约 1s 就绪。节点历史已做 16 MiB 有界读取。配置初始化/journal 恢复仍是安全关键同步路径；没有证据支持继续改启动顺序，后续需按阶段 profiling 而非猜测 |
| T-03 | 探测并发与切换滞后 | 节点探测并发上限、切换阈值与冷却；复用已有健康历史 | 完成：健康探测在 `CoreManager` 统一限制最多 4 个节点同时探测（每个节点内部 3 个 endpoint 并行），覆盖自适应、批量和命令入口；历史选择保留 10% 可用率滞回阈值；自适应探测间隔 30/120/300 秒，巡检间隔 2 至 10 分钟，控制器挂起重启需 3 次失败且冷却 10 分钟。巡检确认“人工优选”当前节点失败时，条件校验后切到同组已测健康候选；健康/未测选择不动，无健康候选不切换。条件切换与手动选择串行化并复核当前项、组成员和候选健康。发现延迟仍受 2 至 10 分钟巡检调度限制，不承诺 500ms 内发现 |
| T-04 | 订阅增量刷新 | 内容去重、失败保留旧配置、单订阅隔离 | 源码审计完成：ETag/Last-Modified 条件请求与 304 仅更新订阅头/mtime；下载和响应有 10 MiB 上限；内容验证后经临时文件/备份提交，活动配置激活失败回滚；批量刷新并发上限 3、单项错误隔离；运行配置 hash 相同跳过热重载。相关单元测试覆盖 validators、文件提交/回滚和 runtime hash；真实订阅端点行为未做在线集成验证 |
| T-05 | 日志/缓存/临时文件有界与清理 | 确认所有队列、日志、历史都有上限 | 完成桌面端缓存、日志缓冲/留存、节点历史和临时文件生命周期审计。节点历史读取上限 16 MiB，最多 500 节点 × 50 次/节点；DoH 正结果缓存上限 1024 项并按 TTL 回收；GeoIP 国家缓存上限 4096 项并按 TTL/最旧项淘汰；通知去重 FIFO 上限 512 项；更新状态读取/写入上限 1 MiB、最多 512 条；应用日志轮转 2 MiB × 5，Mihomo 日志单文件 5 MiB 并轮转旧文件；日志 SSE 原始行上限 1 MiB、总缓冲 4 MiB、批次最多 32 条，现另将单条展示消息限制为 16 KiB 且拒绝超长完整行，前端当前/暂停队列各最多 500 条；临时文件使用 Drop 清理并在启动时清扫过期文件。日志边界新增定向回归测试，桌面壳与全仓规定检查通过 |
| T-06 | 发行包体积基线 | 用 release 构建记录 Windows/macOS/Linux/Android/iOS 产物大小 | 部分完成：已测 Windows x64 release 主程序与 NSIS 安装包；macOS/Linux/Android/iOS 产物尚未测量 |
| T-07 | 移动端耗电 | 后台探测退避、随网络/电量/休眠调整 | 部分完成：Android VPN 服务无周期性 health probe，网络变化由系统 callback 触发并 debounce 3 秒后重建隧道；WebView 隐藏时轮询停定时器、恢复可见后立即刷新，代理页 adaptive probe 只对选中节点按 30s 最小间隔/健康建议调度。新增隐藏/恢复轮询测试；未实现电量状态策略，Android Doze/OEM 后台限制及真实耗电仍需设备测量 |
| T-08 | 长期运行 | 24h / 72h / 168h 内存与 CPU 观察 | 进行中：两次 5 分钟隔离样本已记录；当前源码 Windows 隔离实例的 24h 进程树采样已启动（86,400s），状态见本地忽略文件 `build/optimization/t08-current-source-24h-status.json`，结果尚未产生。短测/单机结果不能替代 72h/168h 观察或代表其他主机 |
| T-09 | 五平台构建矩阵 | Windows/macOS/Linux/Android/iOS 编译与模拟器结果 | 部分（CI 平台作业） |
| T-10 | DNS/IPv6/TUN 泄漏测试 | 代理故障时不直连、正常直连规则不受影响 | 静态审计完成；抓包验证待真机 |

## 隐私与安全加固台账（feat/privacy-security-hardening）

阶段 1–7 及三轮复审修复已提交至 `58511c3`（基线含 `309e843`、`c0143af`）。全量验收：check/clippy 双包、core 123 tests、client 323 tests/1 ignored、前端 32 files/199 tests、CI 44 tests、typecheck、diff-check 全绿。终轮独立复审子 Agent 两次因模型用量限制未运行，五项收敛修复由源码级逐项核实替代（durable rename 语义、geodata 锁顺序、Android stop token 单次失效、退出单临界区、supervisor 收尾/重启分离）。

| 编号 | 项目 | NOT_VERIFIED 原因 | 所需验证条件 | 验证方法 |
|---|---|---|---|---|
| S-01 | Windows WFP kill switch 实机行为 | 需管理员权限真实网卡环境 | Windows 实机 + 管理员会话 | 开启 kill switch + TUN 后断开核心，确认全部流量被阻断且无直连泄漏；`netsh wfp show state` 核对过滤器 |
| S-02 | Android 真机 VPN 生命周期 | 无 Android SDK/设备 | 真机 + 已安装 debug 构建 | 启动/停止/重启 VPN、profile 切换触发 restart、后台切换 kill switch 生效；`adb shell dumpsys` 核对 tunnel 状态 |
| S-03 | 真实流量 DNS/IPv6 泄漏抓包 | 需真实流量与抓包工具 | 实机 + Wireshark/tcpdump | 代理故障时观察 53/853 明文 DNS 与 IPv6 直连；对照 kill switch 开关两种状态 |
| S-04 | 断电故障注入（marker durability） | 需强制断电不可在本环境复现 | 实机或 VM 快照回滚 | 在 backup restore 各阶段强制断电，重启后核对 marker/config/profiles/enabled 同属一个快照 |
| S-05 | Mihomo stdout/stderr 落盘脱敏 | 已实现（本分支）：`piped()` + 后台脱敏线程逐行过滤后写盘 | 已随 S-01/S-02 实机验证一并确认 | 检查 `logs/mihomo-*.log` 不含节点凭据/订阅 token（规则含 ss/vmess/trojan 等载荷、URL userinfo、token/password 查询参数）；7 项 `log_scrub` 单测已过 |

已接受残留风险：S-05；用户主动导出的备份/配置文件本身包含节点凭据与订阅 token（属预期功能，非泄漏路径）。

## 测量记录

| 日期 | 项目 | 方法 | 结果 |
|---|---|---|---|
| 2026-12-26 | 代码/订阅管线基线 | `cargo run --release -q -p clashedge-bench --bin bench-baseline -- --quick --label origin-main --out-dir build/optimization`；origin/main `6b4b1d3a5ae9c1f4c13b90968cc8719c811e43ed`，Windows x64，Intel64 Family 6 Model 197 Stepping 2，14 逻辑处理器；20 次、预热 2 次 | 基准报告：403 个 tracked 文件、3,104,199 B tracked 内容、66,267 行、59,343 非空行；订阅管线 P50 5.619 ms、P95 10.067 ms。原始 JSON 在本地忽略目录 `build/optimization/baseline-6b4b1d3-origin-main.json`；这不是完整应用启动或内存基线 |
| 2026-12-26 | 运行中进程树资源初采样 | `powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/bench/measure-process-tree.ps1 -RootProcessId 12376 -SampleSeconds 30`；Windows CIM 父子 PID + 创建时间归属 | 9 个进程：ClashEdge 1、WebView2 6、Mihomo 1、conhost 1；最终工作集合计 518.36 MiB、私有提交合计 626.05 MiB；30 秒累计 CPU 2 秒，即 6.67% 单逻辑核，来自 Mihomo。应用版本 1.1.0，SHA-256 `74656EAD6694C53D8D62D595994E27465811F2E2F14A692EA3E2F302D09516FC`，不是已确认的基线构建且负载未受控；工作集加总可能重复共享页，私有提交不等于私有工作集。原始 JSON 位于本地忽略目录 `build/optimization/process-tree.json`，仅作线索，不作为正式前后对照 |
| 2026-12-26 | 启动链路源码审计 | 追踪 `lib.rs::run` 的 Tauri `setup` 同步段、后台任务及 `CoreManager::new` 调用链 | 同步路径：数据目录解析、`ConfigManager::init`、代理 journal 恢复、`CoreManager::new`（含节点健康历史加载）、托盘与隐藏主窗口创建。autostart 修复、网络 watchdog、核心启动/重试、临时文件清理、订阅刷新、规则更新、巡检、更新检查均已异步调度或延后。配置/journal 顺序涉及安全恢复，不擅自移出；现有日志只有 setup 总耗时，需按阶段测量后再决定优化。GNU host 首次构建因缺少 `dlltool.exe` 失败；随后使用已安装的 MSVC toolchain 成功构建，但未启动应用，尚无当前源码运行时数据 |
| 2026-12-26 | 节点历史输入上限 | `NodeHealthHistory::load` 使用 `File::take(16 MiB + 1)` 后再反序列化；超限返回默认内存状态并保留磁盘原文件 | 正常历史重载及超限历史保护回归测试通过；MSVC 桌面壳全量 lib 单测 287 通过、1 项需隔离真实 Mihomo/网络而忽略；MSVC clippy 全绿。测试命令：`cargo +1.97.1-x86_64-pc-windows-msvc test -p clash-edge --lib` |
| 2026-12-26 | 当前源码 Windows 构建 | Visual Studio 2026 BuildTools 环境 + Rust `1.97.1-x86_64-pc-windows-msvc`：`cargo +1.97.1-x86_64-pc-windows-msvc build --target x86_64-pc-windows-msvc -p clash-edge --bin ClashEdge` | 当前分支 `optimize/system-baseline` 的桌面二进制构建成功；未启动该二进制，以免碰触现有用户代理/系统代理状态，真实运行基准仍待隔离配置场景 |
| 2026-12-26 | 当前源码隔离启动与空闲资源基线 | 使用 Tauri `--config build/optimization/isolated-tauri.json` 构建唯一 identifier，数据目录和 WebView2 profile 位于 `build/optimization/isolated/`；从现有本机数据只读复制 GeoIP/GeoSite/Country 数据到隔离目录，避免首次启动尝试联网下载；运行 `scripts/bench/measure-process-tree.ps1 -RootProcessId 9140 -SampleSeconds 30 -OutputPath build/optimization/isolated-process-tree-healthy.json` | setup 2.731s，Mihomo 就绪约 1s 后采样；10 进程：ClashEdge 43.36/8.15 MiB WS/private commit，Mihomo 46.45/81.25 MiB，WebView2 6 个进程合计 410.95/192.66 MiB，conhost 合计 29.54/4.99 MiB；全树 530.29/287.06 MiB，CPU 1s/30s（3.33% 单核，来自 WebView2）。HKCU Run 自启动项和 Internet Settings 代理字段前后相同；采样进程退出后无残留。初次隔离尝试因空数据目录触发 GeoSite 下载、内核未就绪而作废，未计入基线 |
| 2026-12-26 | DoH 结果缓存上限 | `util/fetch/doh.rs` 插入成功解析时清除 TTL 过期条目；缓存到 1024 项后淘汰最旧条目，保持原 60s 命中 TTL 和失败不缓存语义 | 新增过期回收及容量淘汰测试；`cargo test -p clash-edge --lib` 289 passed / 1 ignored，`cargo clippy -p clash-edge --all-targets -- -D warnings` 通过；仓库规定 core、前端、CI 验证全绿 |
| 2026-12-26 | 通知去重缓存上限 | `util/notify.rs` 用有界 FIFO 保留最近 512 个 `send_once` key；发送失败只清除对应代际，避免并发淘汰后误删同 key 的新预留 | 4 项回归测试覆盖重复抑制、FIFO 容量、失败后重预留和旧失败不清新预留；`cargo test -p clash-edge --lib` 293 passed / 1 ignored，桌面壳 clippy、core clippy/test、前端 typecheck/test、CI tests 全绿 |
| 2026-12-26 | 自动更新状态文件有界化 | `util/update_status.rs` 读取最多 1 MiB + 1 字节检测超限；仅接受最多 512 条最新状态；写入前限制序列化体积为 1 MiB；超限现存文件触发写入跳过，保留原内容 | 4 项新增测试覆盖状态 key churn、同秒保留本次写入、超大输入不覆盖及输出字节上限；桌面壳 `297 passed / 1 ignored`，core `102 + 1` 测试、前端 `195` 测试、CI `44` 测试均通过，clippy/typecheck/fmt 全绿 |
| 2026-12-26 | 链路状态刷新与测试隔离 | `LinkHealthCache` 仅在状态改变时通知 `core-status-changed`，让巡检/移动端探测结果刷新前端；DoH 网络测试不再清空共享缓存，避免并行测试相互干扰 | DoH 定向测试连续 5 轮各 `9 passed`；桌面壳 `297 passed / 1 ignored`，core `102 + 1` 测试、前端 `195` 测试、CI `44` 测试通过，clippy/typecheck/fmt 全绿。运行中的已安装版本未被替换 |
| 2026-12-26 | GeoIP 国家缓存淘汰 | `util/geoip.rs` 满载时从全表清空改为先按命中/未命中 TTL 清理，再淘汰最旧项；容量维持 4096 | 2 项新增测试覆盖最旧项淘汰及过期项优先清理；GeoIP 定向测试 `8 passed`，桌面壳全量 `299 passed / 1 ignored`、clippy 和 fmt 通过 |
| 2026-12-26 | 订阅刷新源码审计 | 追踪条件请求、响应大小限制、严格校验、文件提交/回滚、批量并发和运行配置 hash | 确认 304 metadata-only 路径不重载核心；非 304 先写同目录临时文件，验证后备份替换，活动配置失败恢复旧文件；批量上限 3 且分别记录结果。边界由现有单元测试覆盖，未发起真实订阅网络请求 |
| 2026-12-26 | SSE 日志单行与驻留内存边界 | 检查后端流缓冲与前端历史队列组合上界 | 后端拒绝超过 1 MiB 的完整日志行，并把展示消息 UTF-8 安全截断至 16 KiB；新增超长记录拒绝及多字节截断测试，定向测试 2 项通过 |
| 2026-12-26 | 节点健康探测并发边界 | 审计 UI 批量、自适应和后端命令路径是否共享并发上限 | UI 批量已有 10 节点分批，但单节点 3 endpoint 并发且自适应/命令调用可与其交叠；在 `CoreManager` 增加共享 4 permit 限流，最多 12 个 health endpoint 请求同时运行。定向测试验证许可上限；节点历史滞回 5 项、巡检阈值/冷却 11 项测试通过 |
| 2026-12-26 | Windows x64 release 二进制体积 | Visual Studio 2026 BuildTools + Rust `1.97.1-x86_64-pc-windows-msvc`；执行 `cargo build --release --target x86_64-pc-windows-msvc -p clash-edge --bin ClashEdge` | `apps/client/src-tauri/target/x86_64-pc-windows-msvc/release/ClashEdge.exe` 为 14,876,160 bytes（14.19 MiB），SHA-256 `FA01944E3331564EED11A03DDC8BDE7210F6C08EE47800BF05438B5837780D12`。这是主程序二进制，不含安装器；本机未发现 Android SDK/JDK、Apple/Xcode 或 Linux host 环境，其他平台未构建 |
| 2026-12-26 | Windows x64 NSIS 发行包体积 | 当前图标资产下重新执行 `pnpm.cmd --filter clash-edge tauri build --bundles nsis`；Visual Studio 2026 BuildTools + Rust `1.97.1-x86_64-pc-windows-msvc` | Tauri release build 成功并生成 `apps/client/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/ClashEdge_1.1.0_x64-setup.exe`：3,994,908 bytes（3.810 MiB），SHA-256 `3E2EBF723346ED8B786875F52EDCBC70A592891A3700D23301ED9EF6774EA070`。打包后主程序经 bundle type patch 为 15,044,096 bytes（14.347 MiB），SHA-256 `94B515E359251FE0594D6842BADEAAF21628C6D8392B75D7DC5EBAB46A3C51A9`；release build 用时 6 分 22 秒 |
| 2026-12-26 | Windows x64 NSIS 当前状态色发行构建 | `pnpm.cmd --filter clash-edge tauri build --bundles nsis`；Visual Studio 2026 BuildTools + Rust `1.97.1-x86_64-pc-windows-msvc` | release 构建成功；NSIS 为 3,997,796 bytes（3.813 MiB），SHA-256 `6FEE1A64E8A838FEFEB709912A6428E935192848BB6DB683AAC17F695E8206B3`；bundle-patched 主程序 15,045,632 bytes。`proxy::journal::tests` 14 passed，覆盖代理 journal 持久化、失败与恢复边界。当前便携版及隔离采样实例仍在运行，未覆盖/安装用户实例；该条是构建与单测证据，不冒充新发行包真机安装验证 |
| 2026-12-26 | T-06 其余平台构建环境盘点 | `rustup target list --installed`；PowerShell `Get-Command` 检查 `java/adb/sdkmanager/ndk-build/xcodebuild/pkg-config/cmake/ninja/gcc/clang`；检查 Android 环境变量和常见 SDK 路径；`wsl.exe --list --quiet` | Rust 仅装有 `aarch64-linux-android`、`aarch64-apple-ios`、`x86_64-unknown-linux-gnu` 相关非 Windows targets；Android SDK/JDK 命令、环境变量和常见安装目录均缺失；`xcodebuild` 缺失；Linux native build tools 缺失，WSL 未安装且无 Linux distro。故当前 Windows 主机没有可继续生成 Linux/Android/iOS release 包的运行环境；未仅凭 Rust target 已安装虚报构建结果 |
| 2026-12-26 | 移动端后台探测与休眠响应审计 | 跟踪 `mobile_vpn.rs`、Android `ClashVpnService`、`ProxiesView`、`useAdaptiveProbe` 与 `usePolling` | Android service 仅在 VPN 启动后做一次延迟 2s 的链路探测；长期 tunnel 由前台 VPN service 承载，网络 callback 合并 3s 后重启 tunnel，没有周期性 health poll 或持锁唤醒。UI 隐藏时停止轮询定时器，显示时立即恢复；代理页仅在可见且 core running 时对当前节点自适应探测。新增 `usePolling.spec.ts` 隐藏 30s 不轮询、恢复立即执行且回到 1s 周期的确定性测试；UI 31 files / 196 tests 通过。未测 Android Doze、电池 saver 或厂商策略，且当前主机无 Android SDK/真机 |
| 2026-12-26 | T-08 当前源码隔离短时运行（原始 debug 配置） | `pnpm.cmd --filter clash-edge tauri build --debug --no-bundle --config build/optimization/isolated-tauri.json`；`scripts/bench/measure-process-tree.ps1 -RootProcessId 31160 -SampleSeconds 300 -OutputPath build/optimization/t08-current-source-5m.json` | 300s，10 个进程；WS 514.29→637.82 MiB（+123.53 MiB），private commit 287.97→383.63 MiB（+95.66 MiB），CPU 9s（3% 单核）。这次 debug 构建创建 console/conhost，触发截图中的日志窗口；随后修正 subsystem 并重跑，不把首次启动增长单独认定为泄漏 |
| 2026-12-26 | Windows debug 控制台窗口修复 | `main.rs` 将 Windows subsystem 属性从仅 release 条件调整为所有 Windows 构建；以隔离配置重建 debug app，并用 Visual Studio `dumpbin /headers` 检查 debug 与 release PE | debug 与 release 均报告 `2 subsystem (Windows GUI)`；新 debug 实例实际启动，Tauri 主窗口存在，日志写入隔离文件，不再附加控制台。改动不更改 release subsystem（原已为 GUI），让 debug/beta 测试包也不显示终端日志窗口 |
| 2026-12-26 | 托盘工作状态指示可辨识度 | 状态色遮罩从右侧最短装饰线改为 logo 中间的宽带； light/dark 共享 token 更新为 idle `#5073B8`、rule `#187C4A`、global `#A75F00`、direct `#087C9C` | 中间带在 32px 图标中单独着色；顶带与右侧短线保留原白色。四种颜色对白色带的对比度约 4.68:1–5.22:1；`tray::builder::tests` 5 passed、clippy/fmt、tokens `--check` 和规定全仓检查通过 |
| 2026-12-26 | 托盘状态色实际状态刷新 | 状态色计算纳入 `CoreStatus`；核心未运行/启动失败显示 idle，核心运行时始终按 rule/global/direct 模式着色，不依赖系统代理或 TUN 开关；生命周期错误及 supervisor 自愈状态变化调度托盘刷新 | 定向 tray 测试 5 passed（覆盖系统代理与 TUN 都关闭时的三种模式色及停止/错误 idle）；此前全量桌面壳 302 passed / 1 ignored，core 102 passed，UI 196 passed，CI 44 passed，fmt/clippy/typecheck 通过 |
| 2026-12-26 | Windows NSIS 隔离安装启动 smoke | 用唯一 identifier `com.clashedge.smoke.isolated` 和独立五个数据目录构建、静默安装至 `build/optimization/smoke/install`；启动 PID 36368，检查 WebView 主窗口响应及 HKCU 系统代理注册表前后值 | 安装成功、窗口响应、系统代理注册表未变化；但日志发现 NSIS 目录缺 `sidecar/clash-edge-core.exe` / `mihomo-win64.exe`，核心进入 Error，故未验证有效代理模式下的托盘颜色。该 Tauri NSIS 包不是当前官方 portable ZIP 发布产物，不能作为完整可用发行包或 active-state 运行证据 |
| 2026-12-26 | T-08 当前源码隔离短时运行（GUI subsystem 修复后） | 同一隔离配置与进程树脚本；`SampleSeconds 300`，原始 JSON `build/optimization/t08-current-source-gui-5m.json` | 302.6s，9 个进程，其中 1 个 `conhost.exe` 是 Mihomo 子进程；ClashEdge 根进程为 GUI subsystem。WS 493.90→507.53 MiB（+13.63 MiB），private commit 288.54→278.61 MiB（−9.93 MiB），CPU 3s（1% 单核）。仅是一次本机 5 分钟启动后观察；不能替代 24h/72h/168h 测试 |
| 2026-12-26 | T-08 当前源码隔离 24h 采样（进行中） | 隔离配置 `build/optimization/isolated-tauri.json`；GUI subsystem debug 二进制 SHA-256 `99B727D368AE343596FDA849EA1299A4F57500D3684F91CD9BA459CD64DB2D03`；运行 `scripts/bench/measure-process-tree.ps1 -RootProcessId 24884 -SampleSeconds 86400 -OutputPath build/optimization/t08-current-source-24h.json` | 已启动；状态 JSON `build/optimization/t08-current-source-24h-status.json` 记录 UTC 开始时间 `2026-12-26T09:14:56.5350013Z`、root PID 24884、worker PID 11460。启动复核确认隔离 app 和 Mihomo 均运行、`system-proxy: false`、TUN `enable: false`；最终结果尚未产生，采样完成前不得视为 24h 证据 |
| 2026-12-17 | 前端产物体积 | `apps/client/dist` 文件求和 | 约 419 KB / 32 文件 |
| 2026-12-17 | 仓库最大文件 | `git ls-files` + 文件大小排序 | `icon.icns` 326 KB |
