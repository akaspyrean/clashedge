# 配置详解

> 面向想理解或手动调整 `Data/` 的用户。日常使用不需要编辑这些文件。

## 目录

```
Data/
├── config.yaml            # 应用配置（本页描述的就是它）
├── runtime-config.yaml    # 由应用生成、mihomo 实际加载，勿手改
├── profiles/              # 订阅与本地节点文件
│   └── <name>.yaml
├── subscriptions.json     # 启用的订阅集合
├── rules/                 # 内置规则集（签名清单更新）
├── logs/
├── core-session.json      # 内核 PID / 映像路径
└── proxy-session.json     # 系统代理恢复日志（异常退出时使用）
```

`profiles/*.yaml` 的头部注释保存订阅地址、UA、ETag、Last-Modified 与
`Subscription-Userinfo`；订阅 URL 含 token，请在迁移/分享前自行脱敏。

## config.yaml

顶层键是 `GeneralConfig` 与 `ProxyConfig` 的扁平合并（kebab-case），另有
`tun`、`dns`、`advanced`、`locale`、`rule-providers`、`proxy-groups`、`rules`、
`per-app`。未知顶层键会原样保留并写回；其中 `proxies` 仅在未加载任何订阅时
作为节点来源。

### 常规

| 键 | 默认值 | 说明 |
| --- | --- | --- |
| `mixed-port` | `7890` | HTTP / SOCKS 混合端口 |
| `allow-lan` | `false` | 允许局域网访问 |
| `bind-address` | 空 | 允许局域网时可指定绑定地址 |
| `lan-allowed-ips` | `[]` | 允许局域网时的来源白名单 |
| `log-level` | `error` | `debug` / `info` / `warning` / `error` / `silent` |
| `ipv6` | `false` | 是否启用 IPv6 |
| `geodata-mode` | `manual` | `manual` / `use-external` / `remote` |
| `geo-auto-update` | `true` | GeoIP / GeoSite 自动更新 |
| `auto-update-subscription` | `true` | 订阅自动刷新 |
| `auto-check-update` | `true` | 启动后检查应用更新 |
| `sniffer` | `false` | 域名嗅探 |
| `find-process-mode` | `off` | `off` / `strict` / `always` |
| `mode` | `rule` | `rule` / `global` / `direct`（旧键 `proxy-mode` 仍可读） |
| `profile` | 空 | 当前激活的订阅名；空时运行时按 `DIRECT` 处理 |
| `system-proxy` | `false` | 系统代理的用户意图 |

### 控制器

| 键 | 默认值 | 说明 |
| --- | --- | --- |
| `external-controller` | `127.0.0.1:9090` | 只允许回环地址；端口被占时本次会话自动改选 |
| `secret` | 占位值 | 首次启动自动轮换为随机密钥；界面接口返回时脱敏为 `********` |

Windows 上常规控制器请求走由 `secret` 派生的命名管道；`/logs` 长连接走带
密钥的 loopback HTTP。

### TUN

| 键 | 默认值 |
| --- | --- |
| `enable` | `false` |
| `stack` | `mixed`（`mixed` / `system` / `gvisor`） |
| `auto-route` | `true` |
| `auto-detect-interface` | `true` |
| `interface-name` | 空（Windows 运行时使用 `ClashEdge`） |
| `strict-route` | `true` |
| `endpoint-independent-nat` | `true` |
| `dns-hijack` | `["any:53", "tcp://any:53"]` |

开启 TUN 需要管理员权限。
Windows 运行时将此名称作为 Mihomo TUN 设备名，并用精确网卡别名识别 WFP 放行接口；
未配置时固定使用 `ClashEdge`，不通过默认路由猜测网卡。
Kill Switch 保留本地网段连接，但会阻止非 Mihomo 进程绕过 TUN 向任意 DNS 服务器发起
TCP/UDP 53 请求。

### DNS

| 键 | 默认值 |
| --- | --- |
| `enable` | `true` |
| `listen` | `127.0.0.1:9053` |
| `ipv6` | `false` |
| `enhanced-mode` | `fake-ip` |
| `fake-ip-range` | `198.18.0.1/16` |
| `prefer-h3` | `false` |
| `fake-ip-filter` | 局域网 / NTP / STUN / NCSI 等常见域名 |
| `default-nameserver` | `223.5.5.5`、`119.29.29.29` |
| `nameserver` | `https://1.1.1.1/dns-query`、`https://8.8.8.8/dns-query`（境外域名，随规则走代理） |
| `nameserver-policy` | `geosite:cn,private` → `https://dns.alidns.com/dns-query`、`https://doh.pub/dns-query`（境内域名直连解析） |
| `proxy-server-nameserver` | `223.5.5.5`、`119.29.29.29`（必须是明文 DNS） |
| `doh-endpoints` | `[]`（空 = 内置 223.5.5.5 / 1.1.1.1） |
| `disable-doh` | `false` |

### 高级

| 键 | 默认值 | 说明 |
| --- | --- | --- |
| `geoip-url` | 空 | 自定义 GeoIP 源 |
| `geosite-url` | 空 | 自定义 GeoSite 源 |
| `tcp-concurrent` | `false` | 并发连接解析出的多个 IP |
| `unified-delay` | `false` | 统一延迟计算口径 |

### 分应用代理（仅 Android VPN）

`per-app.mode` 为 `off` / `allow` / `disallow`，`per-app.packages` 最多 200 个
包名，每个不超过 128 字符。空列表或未知模式一律按 `off` 处理。

## runtime-config.yaml

由 `clashedge_core::config::build_runtime_config` 从 `config.yaml` + 启用的订阅
生成，mihomo 只加载这一份：

- 订阅只贡献 `proxies`；订阅自带的 `proxy-groups` / `rules` 不会被整体采用。
- 内置 6 个策略组（GLOBAL + 扶梯出行 / 人工智能 / 影音视听 / 人工优选 / 自动优选）
  和内置规则链来自 `shared/product.json`。
- 多订阅先按内容去重解析，再合并为统一节点池；流量耗尽或过期的订阅会被排除。
- 内容哈希未变化时不重写文件，也不触发热重载。

需要临时覆盖时，把 mihomo 顶层键写进 `config.yaml` 的未知字段（会保留），但
只有 `proxies` 会被运行时合成消费；其它键不会自动并入运行时配置。

## 相关文档

- 便携包结构：[packaging/portable-layout.md](packaging/portable-layout.md)
- 架构与更新链：[architecture.md](architecture.md)
- 常见问题：[faq.md](faq.md)
