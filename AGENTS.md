# AGENTS.md — 仓库约定（AI 代理与贡献者必读）

## 注释策略（强制）

注释只保留"反常识、必须注释才能理解"的那类，其余全部删除。

**保留判据**（同时满足才保留）：

- 解释的是**为什么**，而不是代码做了什么；
- 离开该注释，后续维护者会误读或误改。

典型合格样例：安全与所有权不变量（如"绝不按进程名杀进程，防止 PID 复用误杀"）、并发与锁纪律（如"std Mutex guard 不得跨 .await 持有"）、失败路径语义（如"journal 必须先于改注册表持久化"）、绕过上游缺陷的 workaround（附 issue/版本出处）、非显而易见的协议或格式约束。

**一律删除 / 不新增**：

- 复述代码行为的叙述性注释（`// 遍历列表`、`// 初始化`）；
- 历史背景流水账、变更日志式注释（"原先是 X，后来改成 Y"）；
- 分区横幅与装饰线（`// ---- Section ----`）；
- 被注释掉的代码；
- TODO / FIXME（任务记录进 `docs/optimization.md` 台账）。

**例外**（不属于清理对象）：

- 文件头 `AUTO-GENERATED` 标记与许可证声明必须保留；
- 生成器模板（`scripts/tokens/build.ts`、`scripts/product/build.ts`）中内嵌的注释是生成物数据，不是代码注释；生成文件一律不得手改；
- 测试文件（`*.spec.ts` / `*.test.ts`）与 docs/ 不适用本策略。

**写法**：新增代码默认不写注释；确需注释时一句以内、只说为什么。改动某行代码时，顺手删除其周边不再满足判据的旧注释。

## 验证

任何注释清理或代码改动后必须跑（全绿才可提交）：

```bash
cargo fmt --check --all
cargo clippy -p clashedge-core --all-targets -- -D warnings
cargo test -p clashedge-core
pnpm typecheck && pnpm test
node --test scripts/ci/*.test.ts
```
