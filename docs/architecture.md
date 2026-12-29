# ClashEdge 架构

> 本文只描述**当前**架构。历史决策、修订记录见 Git history 与 Release notes。

## 定位与原则

ClashEdge 是 **Mihomo 之上的跨平台控制层**：订阅提供节点，ClashEdge 负责分流与策略，
把 80% 高频动作做到极其简单。三个原则贯穿所有决策：

- **Mihomo 能做的，不重做。** 分流、TUN、DNS、规则匹配都是内核的能力。
- **操作系统能做的，不抽象。** 系统代理、自启动直接走 Windows 原生机制。
- **GitHub 能做的，不自己造治理系统。** 发布治理交给 Rulesets / Actions，
  仓库只保留产品安全必需的校验（SHA256、清单签名、Updater 验签）。

## Non-goals

ClashEdge ≠ Mihomo fork、≠ Sub-Store、≠ 规则编辑 IDE、≠ 云同步平台、≠ 插件平台。
高级用户直接编辑 Mihomo YAML。平台壳层只负责 UI、权限与生命周期；订阅解析、
节点归一化、profile 头协议等确定性业务规则必须放在 `crates/clashedge-core`，
禁止在 Windows / Android / iOS 各写一份。

## 仓库结构

```text
scripts/assets.lock.json # 第三方资产（内核/驱动/规则集）的版本/URL/SHA256 锁定
Cargo.toml              # Cargo workspace（default-members 仅 clashedge-core）
.cargo/config.toml      # target-dir 保持历史打包路径
apps/
  client/               # 共享客户端：Tauri 2 Rust 后端（Windows / Android / iOS）
                        #   Vue 3 前端在 shared/ui/
crates/
  clashedge-core/       # 平台无关业务核：订阅解码 / 节点归一化 / 校验 /
                        #   配置模型 / 运行时配置合成（build_runtime_config）
  clashedge-launcher/   # Windows 便携启动器与故障恢复
  clashedge-tools/      # 发布与工程工具（资产准备 / 清单生成）
  clashedge-bench/      # 确定性基准测试
  tauri-plugin-vpn/     # Android / iOS VPN 桥接插件
shared/product.json       # 产品单一来源：组名 / 内置规则集 / 规则链（构建期生成两端常量）
packaging/windows/      # 便携包模板（DefaultData、Other/Help）
scripts/
  # 构建与发布由 GitHub Actions 编排，逻辑在 crates/clashedge-tools
tests/                  # 跨语言共享的测试夹具（Rust 测试使用内联 YAML，无需外部文件）
build/assets/           # prepare-assets 的缓存与 staging（gitignored）
```

## 分层与依赖规则

```text
clashedge-core（纯业务逻辑：订阅 / 归一化 / 校验 / 配置合成，无平台依赖）
        ↑
平台壳层 apps/client（Tauri + shared/ui；Android/iOS 复用同一工程）
```

core 不依赖 tauri/tokio/windows/jni/reqwest；路径依赖保证壳层只依赖一个共享业务核。
平台壳层只做 I/O、权限与生命周期，禁止复制业务规则。

## 共享业务核（crates/clashedge-core）

一个不依赖 Tauri、Windows API 或 UI 的 Rust 库。当前承载：

- `uri_list`：分享链接（ss/vmess/vless/trojan/hysteria2/tuic）与 Base64 订阅解码；
- `normalize`：节点数量 / provider 数量上限、按名去重、保留名改名；
- `subscription`：`# subscribe-url` / `-userinfo` / `-etag` / `-last-modified` /
  `-user-agent` 头部的解析、净化与写回。

边界规则：core 只做确定性纯逻辑，网络、文件、权限、生命周期留在壳层。这样同一份
订阅在便携导出、Windows 导入与移动端之间字节兼容，安全净化规则也只修一处。
apps/client（桌面与移动端 Tauri 工程）通过 path 依赖消费该核；Android 的 VPN 接入由
Kotlin VpnService、iOS 由 Network Extension 负责，真机验证仍未完成。

## 运行时配置合成（clashedge-core::config）

运行时配置合成与语义归一位于共享业务核（单一实现，禁止各平台复制）：

- `config::build_runtime_config`：AppConfig + 激活 Profile → 只含 mihomo 顶层合法键的
  运行时配置；订阅严格白名单（仅 `proxies`）、内置组骨架注入、零节点兜底；
  序列化 / 解析失败以结构化 `ApplicationError` 上抛，不静默；
- `config::merge_rules`：运行时语义校验与归一（proxy mode / find-process-mode /
  tun.stack / geodata-mode / 激活 Profile 兜底）。

Windows shell 仅保留平台 I/O 薄封装：named pipe 名生成、原子落盘、SHA256 哈希、
进程生命周期与注册表副作用。

### 命名约定

跨平台共享 crate 统一使用 `clashedge-` 前缀；共享业务核已由 `edge-core` 更名为
`crates/clashedge-core`（2026-12，独立品牌化提交）。Windows 包名 `clash-edge` 是历史
名称，改名会牵动安装包路径与升级链，暂不调整。

## Windows 端

前端 Vue 3（位于 `shared/ui/`）+ Pinia + Router + vue-i18n；后端 Rust + Tokio + Tauri 2。
依赖刻意克制：不重写 UI 组件库、不引入微前端、不加跨平台运行时。

### 核心不变量

> **界面状态 = 应用状态 = Mihomo 实际状态 = Windows 实际状态。**

任何功能状态变更都必须走同一条链路：

```text
校验 → 持久化 → 重生成 runtime-config → 实时下发给 mihomo → 失败回滚 → 通知 UI/托盘刷新
```

这条链路由 **AppController** 从机制上强制维持：事务串行锁在每个 controller 方法
内部获取并持有到事务结束，command / 托盘等调用方无法绕过，也无法忘记加锁。

### 配置双层模型

- `Data/config.yaml` 是**应用配置**（AppConfig）：locale、geodata 模式、激活的 profile 等。
  设置页暴露的每个开关都必须有后端消费方（不允许"只翻转一个布尔值"的死开关）。
- mihomo 加载的是 `Data/runtime-config.yaml`：由 `core::config::build_runtime_config`
  把 AppConfig 与激活 Profile 合成。**订阅只提供节点**——应用始终使用内置 6 组骨架
  （GLOBAL + 扶梯出行/人工智能/影音视听/人工优选/自动优选）与内置规则链，把订阅节点名
  强制注入叶子组；订阅自带的 proxy-groups/rules 一律不整组采用。

内置规则集一律是本地 `type: file`：刷新由 `geodata::rules` 的**签名清单
更新器**完成（minisign 验签 + 单调版本 + 路径/URL 白名单 + SHA256 + 内容校验 + 事务替换），
不再让 mihomo 从 `main` 分支浮动拉取。GeoIP/GeoSite 写入 **Data 根目录**（mihomo 只读那里）。
清单同时提供 `domain` 行为规则集的 MRS 文件时，运行时优先使用 `rules/<name>.mrs`；YAML 母版里的
非域名规则（如 `IP-CIDR`）拆到 `rules/<name>-extra.yaml`（classical），紧随原规则同目标生效，匹配语义
不变。任一文件缺失或校验失败则回退到 classical YAML。

内置规则链（顺序固定）：
`GEOSITE,private → RULE-SET,direct → RULE-SET,ad → GEOSITE,category-ads-all →
RULE-SET,ai → RULE-SET,media → RULE-SET,proxy → GEOSITE,cn → GEOIP,CN → MATCH`。

### 后端模块

```text
src-tauri/src/
  main.rs           # Tauri 装配：AppState、command 注册、托盘、事件
  commands/         # Tauri command 层：参数 → AppController → Result（不放业务状态）
    profiles/       #   mod.rs 命令层 + validate / files / subscription 逻辑模块
  core/
    app_controller.rs  # AppController：唯一修改边界，事务串行锁 + 全链路内聚
    manager.rs         # CoreManager：struct、状态、REST 透传（门面）
    lifecycle.rs       # 进程生命周期：start/stop/restart/reload（runtime-config 哈希未变则跳过热重载）
    spawn.rs           # 首次启动与崩溃重启共用：写 runtime-config、日志追加+轮转、core-session.json、
                       #   孤儿 mihomo 回收、端口预检（mixed/DNS 占用报占用者；控制器端口被占自动改选）
    supervisor.rs      # watcher、自动重启、崩溃熔断、PID 缓存、绑定冲突检测
    config.rs          # runtime-config 合成（AppConfig + Profile）
    controller.rs      # mihomo 外部控制器 REST 客户端（无进程状态）
    runtime.rs         # 事务链实现（*_locked）与运行时状态投影
    health.rs          # 健康检查
  config/           # AppConfig 的 model / persistence / migration
  proxy/            # system_proxy（Windows 注册表）、journal（状态事务日志）
  geodata/          # download.rs（受限下载/事务替换）、rules.rs（签名规则清单更新器）、
                    # updater.rs（GeoIP/GeoSite 写入 Data 根目录并重载）、sources.rs
  tray/             # 托盘图标与菜单（随系统代理状态变色）
  update/           # 更新检查、清单验签、暂存（含已验签清单）、--verify-staged/--verify-signature CLI
  util/             # fetch/（受限 HTTP 客户端：guards=SSRF 防护（感知 TUN+fake-ip）、client=下载机制）、
                    # paths（便携检测）、atomic、autostart、elevation、hash、
                    # normalizer（仅 provider I/O，解析在 core）、process（持句柄终止/端口占用者）、
                    # temp（RAII 临时文件）
  i18n/             # 后端文案加载
```

### 便携布局（三分离）

```text
ClashEdge.exe            # Rust launcher：设 CLASH_EDGE_DATA_DIR，拉起内层应用
App/ClashEdge/           # Tauri 应用本体 + sidecar/（mihomo-win64.exe、wintun.dll）
App/DefaultData/         # 出厂默认数据（GeoIP/GeoSite/Country.mmdb/config.yaml）
Data/                    # 用户数据（config.yaml、runtime-config.yaml、profiles、logs、rules）
Other/Help/              # 附属文档
```

进程与端口：mihomo 的 PID+映像路径落盘到 `Data/core-session.json`；应用被强杀/崩溃后，下次启动先回收
本应用遗留的孤儿内核（映像路径校验 + 持句柄终止），再做端口预检。终止进程统一走
`util::process::terminate_owned`（不使用 `taskkill`）。

核心所有权：mihomo 只由 `core::spawn` 创建，同一时刻至多一个受管运行实例（含短命的 `-v` 版本探针）。
Windows 上所有 Mihomo 进程被纳入应用级 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，不设内存/CPU 上限），
ClashEdge 异常退出时由内核回收；Unix 上核心运行在独立进程组，Linux 另设 `PR_SET_PDEATHSIG`，应用被强杀后核心
随之退出。正常退出仍先恢复系统代理再停止核心。更新安装器、提权重启的新实例、桌面壳打开的文件夹窗口等
外部/继任进程刻意不纳入核心 Job，以免应用退出时误杀。桌面核心默认 `GOGC=50`；当全部 `domain` 规则集均走 MRS 时再附加软限制
`GOMEMLIMIT=48MiB`（此时活跃堆约 29 MB；classical YAML 下不设，避免低预算 GC 抖动）。移动端内嵌核心
不注入这些参数。

便携判定：`App/portable.dat` **或** `App/clash-edge-core.exe` 存在（改名/换盘符可自愈）。
便携模式下 mihomo 固定解析 `<exe_dir>/App/clash-edge-core.exe`，无 %APPDATA% 静默回退。

## 发布与更新

```text
push v* tag → Quality（fmt/clippy/test/audit/前端测试/build）
           → build：Tauri --no-bundle → prepare-assets 取内核 → package-portable 组包
           → ZIP（ClashEdge-desktop-<ver>-win64.zip）+ SHA256
           → manifest + minisign 签名 → dry-run 校验 → attest → 发布
```

- 触发只有 `push: tags: v*`；tag 不可变由 GitHub Rulesets 保证（仓库设置，非脚本）。
- manifest 强制签名（`TAURI_SIGNING_PRIVATE_KEY`），公钥编译期注入客户端（`update/mod.rs`）。
- Updater 按已签名清单中的版本化 ZIP URL 下载，验 SHA256 + minisign 签名；已验签清单与签名随 ZIP 一起暂存，启动器在
  应用更新前调用当前已安装的内层程序 `--verify-staged` 复验（不信任 `pending.json` 自带哈希），
  应用仍在运行时启动器跳过更新并保留暂存区；应用内"重启并安装"用 `--wait-pid` 等旧进程退出。
- 发布流水线按权限拆分：`build`（只读令牌、无签名私钥，运行第三方构建代码）→ `publish`（写权限+私钥，
  `npm ci --ignore-scripts`），发布前用刚构建的客户端自带验签器（`--verify-signature`）验证签名。
- 第三方资产（mihomo、wintun.dll、内置规则集、geodata）不进 Git：版本/URL/SHA256
  锁在 `scripts/assets.lock.json`，由 `crates/clashedge-tools` 的 `prepare-assets` 物化到 `build/assets/staging/`。
  规则集（含 MRS）、geodata 由 `akaspyrean/external` 的签名规则发布 tag
  （`rules-vYYYY.MM.DD.N`）提供（geodata 由其定时同步 Action 镜像 MetaCubeX/meta-rules-dat），
  lock 固定到具体 release tag 并记录每个文件的 SHA256，与签名清单同源；
  新装包即含当前版本 YAML + MRS + geodata，首次启动无需再下载。升级 = 改 lock 的 tag
  与各文件 sha256 后提交，hash 由脚本逐字节校验，绝不为未知二进制生成可信哈希。
- **运行期**规则与 geodata 的自动更新统一走 external 的签名规则清单
  （`https://github.com/akaspyrean/external/releases/latest/download/rules-manifest.json`）：
  清单验签（minisign）后逐文件按 `rules-v{YYYY.MM.DD.N}` tag 下载 release 资产，
  校验 sha256 / 大小 / 内容结构；防降级拒绝旧版本清单。GeoIP.dat / GeoSite.dat /
  Country.mmdb 与 rules/*.yaml 一起由清单驱动更新；清单不可用时才回退到未签名镜像。

## 测试与质量

- 质量门由 GitHub Actions 直接编排原生检查（`.github/workflows/auto-validate-clashedge.yml` 与 `manual-release-clashedge.yml`）：
  Windows 壳与 `clashedge-core` 的 cargo fmt/clippy/test、cargo audit、cargo deny
  （licenses/bans/sources，见 `src-tauri/deny.toml`）、pnpm audit、Vitest 与前端 build。
  CI 的 `build` job 只跑产物步骤，不重复 `lint-test` 已通过的检查。- Launcher 故障注入测试（`ClashEdge.exe --test-recovery`）纳入 Release：
  5 个 kill 点（pending/verified/swapping/committed/nojournal）必须全部恢复成功。
- 需要人工观察的场景不进仓库门禁，靠长期实际使用发现。

## 已知债务（有意推迟，非遗忘）

- 常规控制器 REST 已走 Windows named pipe（`core/pipe_http.rs` 手写 HTTP/1.1 codec，pipe 名由
  per-install secret 派生，访问依赖 pipe ACL）；`/logs` 长连接仍走带 secret 的 loopback HTTP。
  回环 TCP 的端口预检/自动改选逻辑保留作为就绪与日志流探测。
- 订阅 URL（含 token）仍明文保存在 `profiles/*.yaml` 头注释：DPAPI 加密会破坏"整体迁移到另一台机器"
  这一便携核心卖点，暂缓；需要时应提供"导出时脱敏"。
- Windows ARM64：`scripts/assets.lock.json` 仅 amd64 内核与 wintun。
- Android：与桌面共用 Tauri 工程和共享 Vue UI，Mihomo 内核以 AAR 打包进 APK；
  VPN 由 Kotlin VpnService + Rust 插件桥接驱动。真机 VPN / 代理流量验证仍待完成。
- 新增修改状态的功能时，一律加 AppController 方法。**整个 `src/` 里只有 `app_controller.rs`、
  `runtime.rs`（仅在控制器持锁时被调用）、`persistence.rs` 可以直接 `set_config(..)`**，
  由 `main.rs::architecture_guards` 测试强制；崩溃自愈 / 启动恢复这类内部路径用
  `AppController::disable_system_proxy_intent` 或 `set_config_unless_degraded`。
- 降级模式（config.yaml 损坏）：任何写盘入口都被拒绝，内部路径只改内存；窗口顶部横幅的
  「覆盖并继续」（`confirm_overwrite_corrupt_config`）是唯一的解除方式。
- 控制器端口被占用时的改选地址只存在于 `CoreManager::controller_override`（会话级），绝不写回
  共享配置（共享配置会被任意设置保存落盘）。
- 锁序固定为 `AppController.tx → CoreManager.lifecycle`；持 `lifecycle` 时不得再取 `tx`。
  `AppController::disable_system_proxy_intent` 因此**不持事务锁**（仅走
  `set_config_unless_degraded`，降级安全）：Supervisor 持 `lifecycle` 时可能经崩溃自愈
  调用它，若它再取 `tx`，与「先 `tx` 后 `lifecycle`」的正常路径构成经典 AB-BA 死锁。
- TUN + fake-ip 下本地 DNS 结果不可信：SSRF 守卫改用 DoH（`util/fetch/doh.rs`）取真实地址，
  取不到即拒绝（fail-closed）。DoH 端点可通过 `dns.doh-endpoints` 配置（空 = 内置
  223.5.5.5 / 1.1.1.1）；配置变更时由 `core::runtime::sync_doh_endpoints` 同步到 fetch 模块。
- SSE 日志流（`core/logs.rs`）有双层缓冲上限：单行 1 MiB（无换行时清空）+ 总量 4 MiB
  （硬上限，防长期高频日志累积）。
- 发布权限拆分：`build`（无私钥、无 rust-cache）→ `publish`（`release` Environment；签名
  证书与 minisign 私钥只在此处，Authenticode 签名与 manifest 生成也在此处）。
