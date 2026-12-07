# T07 量化基线

## 目的与范围

本目录提供一个可重复执行的测量入口，用于比较原始提交 `fab99dae744cdae662146a6214e4d1e0cca84928` 与后续提交。入口只测量本地代码、工具链和纯 Rust 管线，不改变产品运行时行为，也不把构建成功当作平台可用性证明。

当前机器可测项目：代码与仓库规模、Cargo/前端检查耗时、订阅解析到运行时配置合成的确定性管线、发布目录（若明确存在）。应用启动、内核就绪、真实代理可用、CPU/内存/句柄、真实网络吞吐、CI 排队/发布耗时以及 macOS/Linux/Android 真机指标，必须由对应环境另行测量；本入口不会伪造这些数据。

## 统一入口

在仓库根目录执行（Windows PowerShell 5.1 或 pwsh）：

```powershell
# 当前工作树（建议先提交产品修改，再测量）
pwsh -ExecutionPolicy Bypass -File scripts/bench/run-baseline.ps1 -Label main-full

# 原始基线：自动创建独立 detached worktree，完成后删除
pwsh -ExecutionPolicy Bypass -File scripts/bench/run-baseline.ps1 -Commit fab99dae -Label original-full -SkipFrontend -SkipBuildArtifacts

# 冒烟检查（20 次采样，跳过耗时工具链步骤）
pwsh -ExecutionPolicy Bypass -File scripts/bench/run-baseline.ps1 -Quick -SkipFrontend -SkipBuildArtifacts -Label smoke
```

结果写入 `tests/baseline/results/baseline-<短提交>[-<标签>].json`。`-Commit` 使用仓库旁的外部工作树，避免 Cargo 向上发现当前仓库的 workspace；`-KeepWorkTree` 可保留工作树用于复核。`-Runs` 和 `-Warmup` 控制进程级采样（完整模式默认 200/20，Quick 为 20/2）。

PowerShell 的执行策略是机器配置而非产品依赖；若当前进程已允许脚本，可直接调用 `scripts/bench/run-baseline.ps1`。

## 测量口径

### 代码与仓库

- 只扫描 `git ls-files` 返回的跟踪文件，忽略 `target`、`node_modules`、`release` 和本地缓存。
- `total_bytes` 是工作树中跟踪文件的字节数；`git_dir_bytes` 是 Git common dir 的实际字节数。工作树使用 common dir，避免把每个 worktree 的元数据重复计入。
- `total_lines` 为规范化换行后的行数，`total_code_lines` 当前表示非空文本行（不是语义代码行）。`by_language` 同时保留 Rust、Vue、TypeScript、Kotlin 等分类，便于后续做精确统计。
- `duplicated_ratio` 仅对 `.rs/.ts/.tsx/.vue/.kt/.kts/.ps1/.py/.mjs` 的去空行、去首尾空白、长度至少 12 的行计算重复比例；它是可重复的粗粒度信号，不等同于重复业务逻辑比例，也不能作为单独删除代码的依据。

### 订阅到配置管线

`crates/clashedge-bench` 复用产品实际消费的 `clashedge-core` 与 `clashedge-application`：URI 列表解析、订阅头剥离/提取、节点归一化、规则合并和运行时配置序列化。每次运行输出阶段耗时、输入/输出字节数和节点计数。

合成输入由入口每次重新生成：300 个确定性的 Shadowsocks 节点和一行应被跳过的无效输入，避免真实订阅凭据进入测试。`single_run.stages_us` 是同一进程内的阶段耗时；`process_level_ms` 每轮启动新进程，测量端到端壁钟时间，因此包含进程启动开销。两者不可混用。

`process_level_ms.stats` 记录样本数、min/max/mean、P50/P95/P99；`samples_ms` 保存排序后的全部样本。完整采样要求至少 200 个样本，Quick 结果只能用于入口冒烟，不用于挑战目标验收。

### 工具链与产物

工具链步骤使用质量门相同的 Cargo/前端命令，并记录 `Status` 和 `ElapsedMs`。缺少 rustfmt、MSVC linker、SDK 或其他依赖时记录失败/跳过原因，不把失败写成通过。`artifacts` 只统计已存在的本地发布目录，入口默认不构建安装包；`-SkipBuildArtifacts` 时不提供产物数值。

## 已测结果（冒烟，非最终验收）

以下数字来自同一台 Windows 机器、同一工具链、同一合成输入的 Quick 运行；完整运行结果应以对应 JSON 为准。

| 指标 | 原始 fab99dae | 当前 main 3b70373 | 备注 |
|---|---:|---:|---|
| 跟踪文件 | 336 | 388 | 当前含 T07 测量入口和共享契约生成文件 |
| 跟踪文件总字节 | 见 `baseline-fab99da-original-smoke.json` | 16,584,547 | 不含 Git 元数据 |
| 文本行 | 418,371 | 421,280 | 含内置规则 YAML |
| Rust 行 | 29,070 | 30,573 | 非空/空行口径见 JSON |
| Vue 行 | 5,864 | 5,864 | 共享 UI 尚未开始 T09 |
| TypeScript 行 | 5,521 | 5,729 | 含生成的契约绑定 |
| 粗粒度重复行比例 | 21.3454% | 20.7866% | 仅 authored code 行信号 |
| Git common dir | 8,626,417 bytes | 8,585,919 bytes | 同一仓库元数据，不能解释为产品瘦身 |
| 管线进程级 P50/P95/P99 | 未提供（原始无 harness） | 36.64/60.49/约 60 ms（20 样本） | 仅 Quick，不作性能承诺 |
| 管线单进程阶段总耗时 | 未提供 | 约 3.75 ms | 300 节点；一次运行，不作统计结论 |

## 明确未验证/阻塞项

- Windows 应用冷/热启动、Mihomo 就绪、代理可用耗时：未由本入口启动产品，状态 `BLOCKED/UNVERIFIED`。
- CPU、内存、线程、句柄、磁盘 I/O、长时间运行：需要专门资源采样器与运行场景，当前 `UNVERIFIED`。
- 原生 Mihomo 对照吞吐/延迟、DNS 泄漏、换网恢复：需要真实内核、节点和网络，当前 `BLOCKED`。
- macOS/Linux 构建与运行、Android 真机安装/VPN：本机没有对应 OS/SDK/硬件，状态 `BLOCKED`，不得宣称支持。
- CI 排队、构建、发布耗时：本地脚本不等于 GitHub Actions 时间，状态 `UNVERIFIED`。
- 原始版本不存在共享 harness 时的管线数值标为未提供；不以当前实现反填历史结果。

## 后续任务复用

T08–T17 的每次性能或稳定性优化都应在相同机器、相同提交说明、相同 fixture 和相同样本数下重新运行入口，并把优化前后 JSON 一起保留。T18 只能引用有明确环境、样本和复现命令的数据；挑战目标未达标时必须保留真实结果。
