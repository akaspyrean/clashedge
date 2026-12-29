# CI 验证架构

本文说明 `.github/workflows/auto-validate-clashedge.yml` 的四层验证、合并门禁、证据复用与缓存边界。
用户向的构建/发行说明见 `build-release.md`。

## 四层结构

| 层 | 作业 | 职责 |
|---|---|---|
| 1. 变更影响分析 | `changes` | 基于 git diff 判定受影响范围；PR 标题检查；分类器与门禁自测 |
| 2. 质量检查 | `quality-ui`、`quality-rust`、`quality-windows`、`dependency-policy` | 前端、平台无关 Rust、Windows 壳层、依赖审计 |
| 3. 平台验证 | `ios-core`、`ios-tauri`、`desktop-cross`、`mihomo-aar`、`android-tauri` | 只在受影响时构建对应平台 |
| 4. 合并门禁 | `validate-merge` | 唯一必需检查：判定“跳过是否合法” |

工作流本身**不加** `paths:` 过滤：必需检查必须在每个 PR 上都出现，否则规则会永远等待。
过滤全部发生在第 1 层。

## 唯一必需检查：validate-merge

规则集 `Protect Main Branch` 只要求 `validate-merge`。它：

- `if: always()`，即使依赖失败也会运行并给出结论；
- 只有**分类器明确判定不需要**的作业才允许 `skipped`；
- 失败、取消、超时、缺失，以及“因依赖失败而跳过”的作业一律判为失败；
- 分类器不可用时把全部作业视为必需，因此不可能“什么都跳过”地通过。

跳过规则集中在 `scripts/ci/job-contract.ts`，必须与工作流里的 `if:` 保持一致；
`scripts/ci/validate-gate.test.ts` 用 #258（平台作业失败仍合并）与 #260（desktop-cross 取消仍合并）
作为必须失败的回归用例。

## 变更分类

`scripts/ci/classify-changes.ts`：

- 使用 `git diff --name-status -z -M -C`，重命名同时分类旧路径与新路径；
- 每个路径可命中多条规则，作用域取并集；
- 未知路径、diff 失败、改动本工作流自身 → `full`（自动扩大范围）；
- `packaging/**`、`scripts/**`、`apps/client/**` 按子目录拆分，没有“一刀切”；
- 输出 impact flags（`ui`、`rust`、`windows`、`macos`、`linux`、`android`、`android_product`、
  `ios_core`、`ios_build`、`go`、`mihomo`、`packaging`、`release_contract`、`docs`、`ci`）与
  紧凑 JSON；每个路径的判定原因写入 job summary。

分类规则有完整 fixture 测试（文档、品牌资源、前端、Core、Windows/Android/iOS 专属、依赖、
CI、跨目录重命名、删除、未知路径）。

### 发布产物命名契约

- `packaging/release-assets.json` 是全部产品发布资产文件名模板、Android ABI 列表与 Gradle 产物前缀映射的唯一来源；
- Rust `clashedge-tools`（编译期 `include_str!`）与 Node `scripts/release/asset-name.ts` 都读取该文件；
- `ci-contract` 作业运行 `scripts/ci/check-release-assets.ts`，校验模板格式、Android ABI 与 Gradle 前缀映射、
  签名/未签名命名配对，禁止工作流硬编码产物名，并要求发行工作流通过命名 helper 覆盖每种资产。修改模板、
  命名脚本或门禁脚本会由 `release_contract` 触发该作业；发布时 `release-helper` 按当前版本与 Android
  签名模式绑定校验和与上传清单。

### 修改规则的步骤

1. 在 `SCOPE_RULES` 增加或调整路径规则（不要写宽泛前缀）。
2. 若新增 impact flag，在工作流 `changes.outputs`、`job-contract.ts` 与相关作业 `if:` 中同步。
3. 更新 `classify-changes.test.ts` 与 `validate-gate.test.ts`。
4. 本地运行 `node --test scripts/ci/`，再用 `actionlint` 校验工作流。

## 合并后证据复用

`main` 的 push 运行会先执行 `scripts/ci/check-reusable-evidence.ts`：

1. 从 squash 提交信息取 PR 号；
2. 比较合并提交的 tree SHA 与 PR head 的 tree SHA；
3. 在 PR head 上查找由 GitHub Actions 产生、结论为 `success` 的 `validate-merge` check run；
4. 只有全部匹配时才跳过重型作业。

任何一步无法证明等价（API 失败、tree 不同、检查缺失）都会回到正常验证。tree 相等同时覆盖了
工作流与脚本版本；证据仅影响非特权的 main 验证，正式发行永远重新执行自己的质量门。

## Merge Queue

GitHub 的 Merge Queue 只对**组织账户**拥有的公开仓库开放。本仓库属于个人账户，因此 API 与网页端
都无法启用。工作流仍然声明了 `merge_group` 事件，仓库转为组织账户后即可直接使用。

在 strict 策略下（分支必须与 main 同步），合并一个 PR 后其他 PR 需要更新分支并重跑检查。这是当前
“个人账户 + 无合并队列”的已知代价。

## 缓存与信任边界

- Rust / pnpm / Go / Gradle / NDK / AAR / XCFramework 缓存都使用内容相关键（工具链、锁文件、
  上游源码、脚本版本）。
- 关键二进制缓存恢复后先校验摘要。
- AAR 缓存通过 `cache-scope` 区分：PR 使用 `pr`，main 与发行流程使用 `trusted`。
- PR 缓存不会进入正式发行流程。

## 发行工作流

`manual-release-clashedge.yml` 保留五平台构建。`workflow_dispatch` 的 `dry_run` 输入只跳过
`publish`（不创建 tag、不发布 Release），其余构建、签名与校验照常执行，用于验证五平台能力。
质量门在 `quality` 作业中完成一次，前端产物上传后由 `build` 复用，不再重复构建。

## 测量口径

- 排队时间与执行时间分开统计：作业 `started_at` 之前属于排队，`started_at → completed_at` 为执行。
- Runner 总时长按作业求和，同时报告原始分钟与按平台倍率加权的成本分钟。
- 样本不足 20 时不计算 P50/P95，也不宣称提升百分比。
