# ClashEdge 三叉戟状态指示系统验收报告

## 交付内容

- 唯一矢量母版：`shared/ui/src/assets/clashedge-brand.svg`（确认版无水滴三叉戟几何，固定 `#2465F0` 背景，三叉戟 `id="proxy-status-trident"`，无位图嵌入）。
- 统一颜色 Token：`design/tokens.json` 中 `primitive.color.trident`（品牌背景 + 五态色），生成 CSS `--ce-trident-*` 与 Rust `TRIDENT_*` 常量；组件与平台代码不再硬编码状态色。
- 五态 PNG 预览（256px）：`design/brand/trident-states/{stopped,rule,global,direct,error}.png`。
- 多尺寸资源：`design/brand/trident-sizes/{16,20,24,32,48,256,512}x*.png`。
- 状态映射：`shared/ui/src/utils/trident-status.ts`（UI）与 `apps/client/src-tauri/src/tray/builder.rs::tray_status_color`（托盘）；托盘刷新在 `apps/client/src-tauri/src/core/runtime.rs`（代次校验防旧状态回退）与 `core/link_health.rs`。
- 对比度报告：`docs/trident-contrast-report.md`。
- 自动化测试：`shared/ui/src/utils/trident-status.spec.ts`、`scripts/ci/trident-assets.test.ts`、`apps/client/src-tauri/src/tray/builder.rs` 测试模块。

## 状态优先级与映射

`ERROR > STOPPED > STARTING / RECOVERING > RUNNING MODE`。Degraded 按异常显示红色；Starting/Recovering 用目标模式颜色；Stopping 在内核确认停止后显示灰色；托盘图标只从真实内核状态刷新，不经 UI 假定。

状态色对照（固定背景 `#2465F0`）：STOPPED `#D3D6DC`、RULE `#A6FF50`、GLOBAL `#FFF200`、DIRECT `#FFFFFF`、ERROR `#FFDFDF`。压缩包内五态 SVG 色值与最终确认色不同，按最新确认色执行并仅沿用压缩包母版几何。

## 验证结果

- `pnpm typecheck` / `pnpm test`（200 passed）/ `pnpm --filter clash-edge build:check`：通过。
- `node --test scripts/ci/*.test.ts`（47 passed，含母版几何、无嵌入位图、多尺寸与对比度断言）：通过。
- `cargo +1.97.1-x86_64-pc-windows-msvc clippy -p clash-edge --all-targets -- -D warnings`：通过。
- `cargo +1.97.1-x86_64-pc-windows-msvc test -p clash-edge -p clashedge-core`（303 + 102 + 1 passed）：通过。
- `cargo audit` / `cargo deny` / `pnpm --filter clash-edge tokens -- --check`：通过。
- 托盘 32px 测试确认仅三叉戟像素被重染、背景保持 `#2465F0`；16/20/24/32/48px 三叉戟像素数分别 57/76/104/182/370，均可辨认。

## 已知限制与发布门槛

- 对比度如实报告：五态均达到 3:1 非文本图形对比度（STOPPED 3.44、RULE 4.06、GLOBAL 4.28、DIRECT 5.01、ERROR 4.02）；仅 DIRECT 达到 4.5:1 普通文本对比度，其余四态依赖应用内文字状态补充可访问性。
- Windows 实机托盘（任务栏缓存、深浅色任务栏、切换与退出）尚未人工验证；按指令在实机验收通过前不发布。
- macOS / Linux 仅保持代码兼容与自动化测试覆盖，未做实机验收。
