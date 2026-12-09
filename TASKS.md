# ClashEdge 第二轮重构任务台账

远端 main 基线：`b11f35e`（第一轮 T07-T18 节点）
本地基线：`b11f35e`，工作区干净，仅 `main` 分支
每次执行前必须 `git fetch origin` 并核对 main 与 origin/main 一致后再开工。

## 审计已确认的问题（R00.01）

| 问题 | 等级 | 现象 | 涉及任务 | 证据 |
|---|---|---|---|---|
| FFI 未接入 | P0 | `clashedge-core/src/ffi.rs` 导出 4 个 no_mangle 函数 + cdylib，但 Android 0 处调用；CI 不编/不链/不测 cdylib | R02.03, R03.01, R03.02 | `apps/android` 全目录 grep `parse_subscription|validate_node|clashedge_core` → 0 匹配；`android-ci.yml` 无 cargo/ffi |
| Android 重复业务逻辑 | P0 | Kotlin 自行实现订阅解析 + 配置生成，与 `clashedge-core` 重复 | R02.03, R03.02 | `SubscriptionParser.kt` 467行；`RuntimeConfigGenerator.kt` 204行；`apps/android/README.md` 自身承认 "duplicated with edge-core" |
| 孤立文件 | P1 | `shared/ui/src/platform-bridge/runtime.ts` 零前端引用；`platform-bridge/generated/*.ts`（20个）零前端引用；`StatusPill.vue` 仅被 spec 引用 | R04.01 | 子代理审计结论 |
| 陈旧 lockfile | P1 | `apps/windows/package-lock.json` 声明与 `package.json` `dependencies: {}` 矛盾 | R04.01 | 子代理审计结论 |
| 生成合同未被前端消费 | P2 | ts-rs 生成 `platform-bridge/generated/*.ts`，前端源码零 import | R02.02, R04.01 | 子代理审计结论 |
| 智能调度/恢复接入 | P1 | 待子代理审计结果（suggest_better_node / CoreStatus / node_health / crash-recovery 是否有实际调用方） | R05, R06 | 审计中 |

## 任务台账（编号唯一，状态见下文）

| 任务编号 | 状态 | 简述 | 依赖 |
|---|---|---|---|
| R00.01 | VERIFIED | 全量审计（已完成上表） | — |
| R00.02 | PARTIAL | 统一测量入口 `scripts/bench/run-baseline.ps1` 已存在，需 smoke 验证可执行 | — |
| R01.01 | PENDING | Windows 功能回归（实际运行验证） | R00.02 |
| R01.02 | PENDING | Windows 启动与资源优化 | R01.01 |
| R01.03 | PENDING | Windows 事件驱动（替换轮询） | R01.02 |
| R01.04 | PENDING | Windows 长时间运行（1h/24h/72h） | R01.03 |
| R02.01 | PENDING | 业务逻辑集中至共享核心 | — |
| R02.02 | PENDING | 统一状态与通信契约 | R02.01 |
| R02.03 | PENDING | 消除重复实现（FFI 接入 Android、删除 Kotlin 重复） | R02.01 |
| R03.01 | PENDING | Android Mihomo 实际接入（VPN 隧道流量） | — |
| R03.02 | PENDING | Android 共享 Rust 核心接入（FFI+JNI） | R02.03, R03.01 |
| R03.03 | PENDING | Android 共享 UI 接入（替换 Compose） | R02.02, R03.02 |
| R03.04 | PENDING | Android 体积优化 | R03.01 |
| R03.05 | BLOCKED | Android 验收（无 Android SDK/真机） | R03.01-R03.04 |
| R04.01 | PENDING | 全量精简（移除孤立文件、陈旧 lockfile、无效依赖） | — |
| R04.02 | PENDING | 规则及配置效率 | R02.01 |
| R04.03 | PENDING | 并发及 I/O 优化 | R01.02 |
| R04.04 | PENDING | 发布产物优化 | R04.01 |
| R05.01 | PENDING | 多维节点健康评价 | R01.03 |
| R05.02 | PENDING | 自适应检测 | R05.01 |
| R05.03 | PENDING | 智能切换 | R05.02 |
| R05.04 | PENDING | 自主诊断 | R05.03 |
| R05.05 | PENDING | 智能调度验证 | R05.04 |
| R06.01 | PENDING | 生命周期 | R01.01 |
| R06.02 | PENDING | 配置事务 | R06.01 |
| R06.03 | PENDING | 网络恢复 | R06.01 |
| R06.04 | PENDING | 故障注入 | R06.03 |
| R07.01 | PENDING | 网络通信审计 | — |
| R07.02 | PENDING | 凭据保护 | R07.01 |
| R07.03 | PENDING | 安全更新 | R07.01 |
| R07.04 | PENDING | 网络安全验证 | R07.01 |
| R07.05 | PENDING | 供应链及权限 | R07.01 |
| R08.01 | DEFERRED | macOS 适配（无本地环境，CI 可构建） | R02.02 |
| R08.02 | DEFERRED | Linux 适配（无本地环境，CI 可构建） | R02.02 |
| R08.03 | DEFERRED | macOS/Linux 构建与验证 | R08.01, R08.02 |
| R09.01 | PENDING | 单一可信数据源 | R02.01 |
| R09.02 | PENDING | 硬编码治理 | R09.01 |
| R09.03 | PENDING | UI 一致性 | R02.02 |
| R10.01 | PENDING | 按变更执行 | — |
| R10.02 | PENDING | 构建效率 | — |
| R10.03 | PENDING | 自动更新 | R09.01 |
| R10.04 | PENDING | 自动故障反馈 | — |
| R10.05 | PENDING | 发布 | R10.03 |
| R11.01 | PENDING | 对标技术吸收（贯穿各阶段） | — |
| R12.01 | DEFERRED | 挑战目标量化 | 所有前置任务 |
| R12.02 | DEFERRED | 三基线对比 | R12.01 |
| R12.03 | DEFERRED | 验收报告 | R12.02 |
| R12.04 | DEFERRED | 产品验收 | R12.03 |

## 阻塞项
- Android 真机/SDK：无本地环境，CI 有 android-ci.yml，标记 BLOCKED 直至具备环境或 CI 可给出可运行 APK
- macOS/Linux：无本地 OS/SDK/硬件，CI 有 macOS/Linux runner 可利用，标记 DEFERRED

## 本次执行计划
1. R00.02：运行 baseline smoke 测试，确认测量入口可用
2. R01.01：Windows 功能回归（以实际运行为准，本机无 VS link.exe 可能阻塞，标记 BLOCKED/UNVERIFIED）
3. R02.03：启动 FFI 接入 Android（交叉编译 cdylib + Kotlin JNI 调用），删除 Kotlin 重复解析/生成
4. R04.01：移除孤立文件 + 清理陈旧 lockfile
