<div align="center">

<img src="apps/client/src-tauri/icons/cat-logo-512.png" alt="ClashEdge" width="88" />

# ClashEdge

**导入订阅即用的跨平台 Mihomo 客户端，内置规则分流，无需手写规则。**

*A cross-platform Mihomo client with built-in routing. Import a subscription and go.*

[![License](https://img.shields.io/badge/License-GPL--3.0-2465F0?style=flat-square&labelColor=15171B)](LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/akaspyrean/clashedge/auto-validate-clashedge.yml?branch=main&label=CI&style=flat-square&labelColor=15171B&color=2465F0)](https://github.com/akaspyrean/clashedge/actions/workflows/auto-validate-clashedge.yml)
[![Release](https://img.shields.io/github/v/release/akaspyrean/clashedge?style=flat-square&label=Release&labelColor=15171B&color=2465F0&prefix=v)](https://github.com/akaspyrean/clashedge/releases)

[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011-2465F0?style=flat-square&labelColor=15171B)](#桌面端)
[![macOS](https://img.shields.io/badge/macOS-2465F0?style=flat-square&labelColor=15171B)](#桌面端)
[![Linux](https://img.shields.io/badge/Linux-2465F0?style=flat-square&labelColor=15171B)](#桌面端)
[![Android](https://img.shields.io/badge/Android-Preview-F0A01E?style=flat-square&labelColor=15171B)](#移动端)
[![iOS](https://img.shields.io/badge/iOS-Preview-F0A01E?style=flat-square&labelColor=15171B)](#移动端)

[下载](https://github.com/akaspyrean/clashedge/releases) · [快速开始](#快速开始) · [文档](docs/index.md) · [常见问题](docs/faq.md) · [贡献指南](CONTRIBUTING.md)

</div>

> 新用户可先看 [简介](#简介) 与 [快速开始](#快速开始)；想理解分流原理，见 [工作原理](#工作原理)。

## 简介

ClashEdge 是构建在 [Mihomo](https://github.com/MetaCubeX/mihomo)（Clash 内核的活跃分支）之上的**跨平台控制层**。

职责划分如下：

- **订阅**：仅作为节点来源。
- **内核**（Mihomo）：负责分流、TUN 与 DNS。
- **ClashEdge**：负责配置生成、内核守护与系统接入。

## 特性

- **便携优先**：Windows 解压即用，`App/` 与 `Data/` 分离，复制整个目录即可迁移。
- **开箱即用**：内置规则链与策略组；内核、Wintun 驱动与 5 个规则集的版本及 SHA256 由 `scripts/assets.lock.json` 锁定并校验（完整性校验，不等同于数字签名），无需编写规则。
- **内核托管**：统一生成并守护 mihomo 配置，支持崩溃自启、端口预检、热重载，以及连续崩溃时的退避通知。
- **订阅与恢复**：支持基于 ETag 的条件刷新与失败退避；唤醒或切换网络后，清理 fake-IP 映射并重新测速优选。
- **状态提醒**：订阅临近到期或流量不足时发送系统通知。

## 平台支持

### 桌面端

| 平台 | 发行状态 | 网络接入方式 | 发行产物 |
| --- | --- | --- | --- |
| Windows 10 / 11 | ✅ 已发行 | 系统代理、TUN（Wintun） | 便携目录 ZIP |
| macOS | ✅ 已发行 | 系统代理 | dmg（Ad-hoc 签名） |
| Linux | ✅ 已发行 | 系统代理 | AppImage / deb |

### 移动端

| 平台 | 发行状态 | 网络接入方式 | 发行产物 |
| --- | --- | --- | --- |
| Android | 🔶 预览 | VpnService（TUN） | apk / aab |
| iOS | 🔶 预览 | Network Extension（PacketTunnel） | 模拟器 / 工程包（未签名） |

**架构说明**：桌面与移动端共用 Tauri 2 工程及 `shared/ui` 前端；业务规则集中在 `clashedge-core`，Android 通过 JNI 桥接复用。移动端 VPN 由 Kotlin `VpnService` 与 iOS `PacketTunnel` 配合 Rust 插件驱动。

> ⚠️ 移动端真机 VPN 与签名流程仍在验证中，详见 [构建与发布](docs/build-release.md) 与 [iOS 说明](apps/client/ios/README.md)。

<details>
<summary>内置规则集（数据来自 akaspyrean/external，数量为实时数据）</summary>

![direct](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fakaspyrean%2Fexternal%2Fmain%2Fstats.json&query=%24.rules.direct.yaml&label=直连系统&style=flat-square&labelColor=15171B&color=2465F0)
![proxy](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fakaspyrean%2Fexternal%2Fmain%2Fstats.json&query=%24.rules.proxy.yaml&label=扶梯出行&style=flat-square&labelColor=15171B&color=2465F0)
![media](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fakaspyrean%2Fexternal%2Fmain%2Fstats.json&query=%24.rules.media.yaml&label=影音视听&style=flat-square&labelColor=15171B&color=2465F0)
![ai](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fakaspyrean%2Fexternal%2Fmain%2Fstats.json&query=%24.rules.ai.yaml&label=人工智能&style=flat-square&labelColor=15171B&color=2465F0)
![ad](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fraw.githubusercontent.com%2Fakaspyrean%2Fexternal%2Fmain%2Fstats.json&query=%24.rules.ad.yaml&label=广告拦截&style=flat-square&labelColor=15171B&color=2465F0)

</details>

## 工作原理

订阅导入后，请求会由内置规则链自动分流：

```mermaid
flowchart TB
    A["导入订阅（仅提供节点）"] --> B["应用生成 mihomo 配置"]
    B --> C{"内置规则链自动分流"}
    C -- "人工智能" --> G1["人工智能组"]
    C -- "影音视听" --> G2["影音视听组"]
    C -- "扶梯出行" --> G3["扶梯出行组"]
    C -- "国内 / 私网" --> D["DIRECT 直连"]
    C -- "广告" --> X["REJECT 拦截"]
    G1 --> P["自动优选 / 人工优选"]
    G2 --> P
    G3 --> P
    P --> M(["节点出口"])
    D --> N(["本地直连"])
    X --> Z(["拦截"])
    classDef brand fill:#2465F0,stroke:#1C55D4,color:#FFFFFF
    classDef soft fill:#EBF1FE,stroke:#2465F0,color:#15171B
    class G1,G2,G3,P brand
    class A,B,C,D,X,M,N,Z soft
```

### 策略组说明

| 策略组 | 类型 | 说明 |
| --- | --- | --- |
| **扶梯出行** | Select | 主出口组，可选自动或人工优选节点，也可选 DIRECT |
| **人工智能** | Select | AI 服务专用出口 |
| **影音视听** | Select | 流媒体专用出口 |
| **人工优选** | Select | 包含全部订阅节点，纯手动选择 |
| **自动优选** | URL-Test | 每 120 秒测速；仅当候选节点比当前快 100ms 以上才切换，避免频繁抖动 |
| **GLOBAL** | Select | 仅用于 Global 模式，规则模式下隐藏 |

## 快速开始

所有发行产物统一发布在 [GitHub Releases](https://github.com/akaspyrean/clashedge/releases)。

### Windows

1. 下载便携版 ZIP 并解压。
2. 运行 `ClashEdge.exe`，在左侧「订阅」→「添加订阅」中粘贴订阅链接。
3. 启动核心，然后开启系统代理或 TUN。

> TUN 模式需要管理员权限，程序会自动请求 UAC。未签名的便携程序可能被杀毒软件误报，参见 [常见问题](docs/faq.md) 与 [配置详解](docs/configuration.md)。

### macOS

1. 下载 dmg 并安装。
2. 添加订阅，启动核心。
3. 开启系统代理。

### Linux

1. 下载 AppImage 或 deb 并安装。
2. 添加订阅，启动核心。
3. 开启系统代理。

### Android（预览）

1. 下载 apk 并安装（需允许未知来源）。
2. 授予 VPN 权限。
3. 添加订阅，启动核心。

### iOS（预览）

暂无正式安装包，仅提供模拟器与未签名工程包，参见 [iOS 说明](apps/client/ios/README.md)。

## 文档

| 类别 | 链接 |
| --- | --- |
| 用户文档 | [文档中心](docs/index.md) · [快速上手](docs/getting-started.md) · [配置详解](docs/configuration.md) · [界面手册](docs/ui-guide.md) · [常见问题](docs/faq.md) |
| 开发文档 | [架构设计](docs/architecture.md) · [设计系统](docs/design-system.md) · [构建与发布](docs/build-release.md) · [便携包结构](docs/packaging/portable-layout.md) |

## 仓库结构

| 路径 | 说明 |
| --- | --- |
| `apps/client/` | 共享 Tauri 2 客户端（Rust 后端） |
| `apps/client/ios/` | iOS 原生扩展：PacketTunnel、Entitlements、Shared |
| `shared/ui/` | Vue 3 前端，五个平台共用 |
| `shared/product.json` | 策略组、内置规则集与规则链的唯一数据源 |
| `crates/` | `core`、`ffi`、`launcher`、`tools`、`bench`、`tauri-plugin-vpn` |
| `packaging/` | Android AAR、iOS XCFramework、Windows 便携版模板 |
| `scripts/` | 构建脚本，以及内核与驱动版本、SHA256 的锁定文件 `assets.lock.json` |
| `design/` · `tests/` · `docs/` | 设计 Token、测试夹具、文档与审计报告 |

## 开发

本地检查命令与 CI 的 `lint-test` 作业保持一致：

```bash
pnpm install --frozen-lockfile
(cd apps/client && pnpm run typecheck && pnpm test)
(cd apps/client/src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --all-targets)
cargo audit
cargo deny --manifest-path apps/client/src-tauri/Cargo.toml check licenses bans sources
```

## 贡献

欢迎提交 Issue 与 Pull Request，完整流程参见 [CONTRIBUTING.md](CONTRIBUTING.md)。简要约定如下：

- 提交信息与 PR 标题使用英文，遵循 [Conventional Commits](https://www.conventionalcommits.org/)。
- 分支从 `main` 创建，每个 PR 聚焦一个目标，默认使用 Squash merge。
- 修改 `design/tokens.json` 后运行 `npm run tokens` 重新生成 `tokens.css` 与 `Tokens.kt`，不要手改生成文件。
- 版本号仅由手动推送的 tag 决定，仓库内的版本字段不参与发布判断。

## 安全

请勿在公开 Issue 中披露漏洞。请通过 GitHub **Security → Report a vulnerability** 私密报告，详见 [SECURITY.md](SECURITY.md)。

## 许可证

本项目基于 [GPL-3.0](LICENSE) 发布。第三方组件的许可信息见 [THIRD_PARTY_NOTICES.md](docs/legal/THIRD_PARTY_NOTICES.md)。

本项目仅用于网络配置、代理管理与技术研究。请自行确认使用行为符合所在地的法律法规及相关服务条款。
