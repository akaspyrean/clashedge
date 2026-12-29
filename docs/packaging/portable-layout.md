# 便携包目录结构与行为

> 描述当前 Windows 便携版（Rust 启动器 + Tauri 应用）的实际布局与行为。
> 相关实现：`crates/clashedge-launcher/`、`apps/client/src-tauri/src/util/paths.rs`、
> `crates/clashedge-tools/src/bin/package-portable.rs`。

## 目录树

```text
ClashEdge/
├── ClashEdge.exe                 # Rust 启动器（包根唯一入口）
├── App/                          # 程序文件（建议只读）
│   ├── ClashEdge/
│   │   ├── ClashEdge.exe         # Tauri 应用本体
│   │   ├── sidecar/
│   │   │   ├── mihomo-win64.exe  # mihomo 内核
│   │   │   └── wintun.dll        # TUN 驱动
│   │   ├── resources/           # 后端 i18n 等静态资源
│   │   └── data -> ../../Data   # 指向包根 Data/ 的目录联接（启动器创建）
│   ├── DefaultData/             # 出厂默认数据
│   │   ├── config.yaml
│   │   ├── Country.mmdb
│   │   ├── GeoIP.dat
│   │   ├── GeoSite.dat
│   │   ├── wintun.dll
│   │   └── rules/*.yaml          # 打包时从已校验的 staging 注入
│   └── portable.dat             # 可选；存在即判定便携
├── Data/                         # 用户数据（可迁移）
└── Other/
    ├── Help/README.md
    └── Licenses/                # GPL-3.0、mihomo 来源说明等
```

`package-portable` 产出的 ZIP 顶层带 `ClashEdge/` 前缀，且**包含一个已播种的 `Data/`**
（默认配置、规则集、GeoData），不是首次运行才创建。

## 三分离

| 层级 | 位置 | 特性 |
| --- | --- | --- |
| 启动器 | 根 `ClashEdge.exe` | Rust 单文件，负责更新事务与拉起内层 |
| 程序 | `App/ClashEdge/` | Tauri 应用 + sidecar，随版本整体替换 |
| 数据 | `Data/` | 用户唯一状态，更新时永不替换 |

## 便携判定（内层应用）

`apps/client/src-tauri/src/util/paths.rs` 按优先级判断：

1. 环境变量 `CLASH_EDGE_DATA_DIR`（启动器总是设置；提权重启也显式传递）；
2. `App/portable.dat` 存在；
3. `App/clash-edge-core.exe` 存在（改名/换盘符后自愈）；
4. `App/` 目录本身存在（部分解压时仍走便携分支，给出明确缺文件提示）。

便携模式下严格使用 `<root>/Data`，不会静默回退到 `%APPDATA%`。

## 启动器行为

### 职责

- 每个包根一个命名互斥量（`Local\ClashEdge.Launcher.<路径哈希>`），协调更新与启动；
- 从 `Data/update-journal.json` 恢复被中断的更新；
- 同步出厂默认数据；
- 维护 `App/ClashEdge/data` → `Data/` 的目录联接；
- 在没有更新待应用且内层未运行时，拉起内层应用；
- 处理启动器的自更新。

### 启动流程

```text
解析参数（--wait-pid / --clash-edge-autostart / --test-recovery / 其余透传）
  ↓
获取包根互斥量（最多等 60s）
  ↓
按 update-journal.json 恢复中断的更新
  ↓
校验 App/ClashEdge/ClashEdge.exe 存在
  ↓
DefaultData → Data：补缺失文件；未被用户改过的基线文件随新版本升级
  ↓
确保 App/ClashEdge/data 联接指向包根 Data/
  ↓
内层未运行且存在 pending 更新 → 应用更新
  ↓
创建 Data/Home、SessionData、AppData、LocalAppData
  ↓
启动 App/ClashEdge/ClashEdge.exe，工作目录为 App/ClashEdge
```

启动内层时设置：

| 环境 / 参数 | 值 |
| --- | --- |
| `CLASH_EDGE_DATA_DIR` | `<root>/Data` |
| `HOME` | `Data/Home` |
| `APPDATA` / `LOCALAPPDATA` | `Data/AppData` / `Data/LocalAppData` |
| `--user-data-dir` | `Data/SessionData`（WebView 数据） |

内层应用由 Tauri single-instance 插件保证只保留一个实例；启动器再次被双击时会拉起
内层进程，由它唤醒已有窗口。

### 命令行参数

| 参数 | 作用 |
| --- | --- |
| `--wait-pid <pid>` | 等旧进程退出再继续（最多 30s；应用内“重启并安装更新”） |
| `--clash-edge-autostart` | 开机自启：静默运行，错误写日志而不是弹窗 |
| `--test-recovery` | 运行更新故障注入恢复测试（开发/发布校验用） |

### 默认数据同步

- 缺失的文件从 `App/DefaultData` 复制到 `Data`；
- `GeoIP.dat` / `GeoSite.dat` / `Country.mmdb` / `rules/*.yaml` 记录在
  `Data/.default-hashes.txt`：只有用户没有改动过、且出厂默认已变化时才升级；
  用户改过的文件保持不变。

## 更新事务

### 暂存区（内层应用写入 `Data/update-staging/`）

```text
update-staging/
├── pending.json           # { zip_path, sha256, version }
├── manifest.json          # 已验签的更新清单
├── manifest.minisig
├── ClashEdge-<version>.zip
└── extracted/             # 启动器解压时创建
```

内层应用的流程：检查 → 下载 → 校验 SHA256 → 用编译进二进制的 minisign 公钥验签清单 →
写入暂存区。下载地址必须落在本仓库 Release 路径下。

### 应用流程（启动器，`Data/update-journal.json` 记录状态）

1. 读取 `pending.json`，锁定 ZIP 并校验 SHA256；
2. 调用**已安装的内层程序** `--verify-staged <dir>` 复验清单签名、版本与 ZIP 哈希
   （不信任 `pending.json` 自带的哈希）；
3. 解压，要求包含 `App/ClashEdge/ClashEdge.exe`；
4. 复制到 `App.new-<txid>`，预检后把旧 `App/` 改名为 `App.old-<txid>`，再换上新的；
5. 后置校验失败或任一步失败 → 恢复 `App.old-*`；
6. 成功后清理备份与暂存区，并按需更新根启动器（`ClashEdge.exe.new-<txid>`）。

Journal 状态：`pending` → `verified` → `swapping` → `committed`，启动器自更新另有
`launcher-stage` / `launcher-swap-old` / `launcher-replace` / `launcher-commit`。
进入 `swapping` 后，出错必须完成新版本或恢复旧版本。

**`Data/` 永远不参与替换**；更新只动 `App/` 与根启动器。

### 运行中更新

内层应用运行时，启动器跳过应用更新并保留暂存区；用户真正退出后，下次启动再应用。
“重启并安装更新”通过 `--wait-pid` 等旧进程退出。

## Data/ 目录

| 路径 | 内容 |
| --- | --- |
| `config.yaml` | 应用配置（界面设置持久化于此） |
| `runtime-config.yaml` | 由配置 + 订阅生成的 mihomo 配置，勿手改 |
| `profiles/*.yaml` | 订阅 / 本地节点文件，头部注释含订阅地址与 UA |
| `subscriptions.json` | 启用的订阅集合 |
| `rules/*.yaml` | 内置规则集 |
| `rules-state.json`、`rules-<version>/`、`rules-staging/` | 规则更新状态与版本目录 |
| `logs/` | 应用日志、`mihomo-stdout.log`、`mihomo-stderr.log`（含 `.old.log`） |
| `core-session.json` | 内核 PID 与映像路径，用于孤儿回收 |
| `proxy-session.json` | 系统代理恢复日志（异常退出后只恢复自有状态） |
| `node-health.json` | 节点探测滚动历史 |
| `update-staging/`、`update-journal.json` | 更新暂存与事务日志 |
| `launcher-error.log` | 启动器在静默模式下的错误 |
| `.default-hashes.txt`、`.geo-last-update` | 默认数据基线、GeoData 更新时间 |
| `Home/`、`SessionData/`、`AppData/`、`LocalAppData/` | 启动器重定向的环境目录 |
| `config.yaml.corrupt-*.bak` | 配置损坏时的原文件备份；确认覆盖前应用保持降级模式 |

`config.yaml` 的字段说明见 [配置详解](../configuration.md)。

## 打包产物

`package-portable` 生成：

```text
release/portable-out/
├── ClashEdge.exe                 # 启动器
├── App/ClashEdge/…               # 应用 + sidecar
├── App/DefaultData/…             # 模板 + 已校验的规则/GeoData/wintun
├── Data/…                        # 默认数据副本
└── Other/…                       # 帮助与许可证
```

随后压缩为 `ClashEdge-desktop-<ver>-win64.zip`，并生成 SHA256 与（配置了密钥时）
`portable-manifest.json(.minisig)`。根 `ClashEdge.exe` 应远小于 5 MB，内层应用则由
`package-portable` 检查大小阈值，防止把启动器误当应用打包。

## 权限与安全

| 路径 | 建议 |
| --- | --- |
| `App/` | 只读（防篡改） |
| `Data/` | 可写（用户数据） |
| `Data/update-staging/` | 可写、可删除 |

- 控制器密钥由每次安装随机生成，只保存在后端；Windows 常规请求走命名管道。
- 系统代理恢复带着所有权校验：注册表已被其它程序改动时不会强行还原。
- 订阅 URL 含 token，明文保存在 `profiles/*.yaml` 头注释；迁移或分享前请脱敏。

## 故障排查

| 现象 | 排查 |
| --- | --- |
| 双击无反应 | 杀毒拦截 → 白名单；尝试管理员运行；查看 `Data/logs/` 与 `Data/launcher-error.log` |
| 提示不是有效应用 | 下载不完整（校验 SHA256）或架构不符（ARM64 需对应内核） |
| 更新后无法启动 | 查看 `Data/update-journal.json` 与根目录的 `App.old-*`；启动器下次会自动恢复，不要先删 `Data/` |
| 配置丢失 / 被重置 | 检查 `Data/config.yaml` 与 `config.yaml.corrupt-*.bak`；降级模式在界面顶部横幅提示 |
| TUN 无法开启 | 需要管理员权限；检查 Wintun 驱动是否被杀毒/企业策略拦截 |
| 端口冲突 | 启动器会在占用时报告占用者；控制器端口会被会话级改选 |

## 核心原则

**程序可替换、数据可迁移、更新可回滚、便携无隐藏依赖。**
