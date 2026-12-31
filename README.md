<div align="center">

# ClashEdge

**让网络代理回归“水电煤”般的安静与纯粹——导入订阅即用的跨平台客户端。**

[![License](https://img.shields.io/badge/License-GPL--3.0-2465F0?style=flat-square&labelColor=15171B)](LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/akaspyrean/clashedge/auto-validate-clashedge.yml?branch=main&label=CI&style=flat-square&labelColor=15171B&color=2465F0)](https://github.com/akaspyrean/clashedge/actions/workflows/auto-validate-clashedge.yml)
[![Release](https://img.shields.io/github/v/release/akaspyrean/clashedge?style=flat-square&label=Release&labelColor=15171B&color=2465F0&prefix=v)](https://github.com/akaspyrean/clashedge/releases)
![Desktop](https://img.shields.io/badge/Desktop-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-2465F0?style=flat-square&labelColor=15171B)
![Mobile](https://img.shields.io/badge/Mobile-Android%20%C2%B7%20iOS-F0A01E?style=flat-square&labelColor=15171B)

[项目定位](#项目定位) · [产品能力](#产品能力) · [系统架构](#系统架构) · [快速开始](#快速开始) · [项目治理](#项目治理)

</div>

### 项目定位

ClashEdge 是构建在 Mihomo（Clash 内核活跃分支）之上的**轻量级跨平台控制层**，致力于消除传统代理软件的配置负担与视觉噪音：

- **工具隐形化：** 摒弃繁杂的仪表盘与手写规则，将策略编排与规则维护收敛于后台。
- **本地数据主权：** 采用 `App/`（程序主体）与 `Data/`（用户数据）分离的便携式目录架构，不引入云端遥测，便于数据迁移。
- **克制的功能边界：** 专注高效分流与稳定守护，主动放弃图形化抓包、内置脚本引擎及 HTTPS 解密（MITM）功能。

---

### 产品能力

| 核心能力 | 实际表现与用户价值 |
| :--- | :--- |
| 开箱即用分流 | 订阅仅作为节点来源；客户端内置规则链，覆盖 AI、影音、代理、直连与拦截五大场景。 |
| 智能节点优选 | 每 120 秒动态测速，仅当候选节点延迟显著优于当前节点时切换，兼顾速度与稳定性。 |
| 自动内核守护 | 统一托管网络内核，支持崩溃退避自启、端口冲突预检、订阅到期提醒及系统唤醒后重置 Fake-IP 缓存。 |
| 透明底层控制 | 开放本地 `Data/` 目录下的标准配置文件，方便高阶用户挂载自定义规则。 |

---

### 系统架构

ClashEdge 采用**控制与执行分离、核心逻辑共享、平台接入解耦**的三层轻量化架构。

```mermaid
graph TD
    A["控制层 · ClashEdge"]
    B["执行层 · Mihomo"]
    C["平台适配层"]
    D["基础支撑"]
    A --- A1["订阅管理"]
    A --- A2["配置编排"]
    A --- A3["内核治理"]
    A -->|配置与控制| B
    B --- B1["智能分流"]
    B --- B2["节点优选"]
    B --- B3["流量转发与 DNS"]
    C -->|流量接入| B
    C --- C1["桌面端 · System Proxy / TUN"]
    C --- C2["移动端 · VPN"]
    D --- A
    D --- B
    D --- D1["App / Data 隔离"]
    D --- D2["安全与隐私"]
```

---

### 快速开始

1. **获取程序：** 前往 [Releases](https://github.com/akaspyrean/clashedge/releases) 下载对应系统的发行包，按平台要求安装或解压。
2. **添加订阅：** 启动主程序，在「订阅」面板中粘贴节点订阅链接。
3. **开启连接：** 启动核心，根据平台选择系统代理、TUN 或 VPN 模式。

> **提示：** 桌面端开启 TUN 模式可能需要管理员权限。遇到安全软件告警时，应先核验发行来源与文件摘要。便携版升级前建议备份 `Data/` 目录。

---

### 项目治理

- **工程质量门禁：** 仓库实行静态检查与安全审计规范，变更需通过自动化验证流水线。
- **供应链完整性：** 核心程序、驱动与内置规则集（同步自 `akaspyrean/external`）的版本与 SHA256 通过锁定清单校验。
- **开源协议与合规：** 本项目基于 **GPL-3.0** 协议发布，仅用于网络配置、代理管理与技术研究，请确保使用行为符合所在地法律法规。
