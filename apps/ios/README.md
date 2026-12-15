# ClashEdge iOS

状态：**源码脚手架完成，未编译、未签名、未运行验证**。

本目录保存 iOS 端的最小原生适配源码。Tauri 2 的 Xcode 工程由
`tauri ios init` 在 macOS 上生成（`apps/windows/src-tauri/gen/apple/`，
不入库），生成后把本目录的 Swift 文件与 entitlements 加入工程即可。

## 组成

| 路径 | 作用 |
| --- | --- |
| `PacketTunnel/PacketTunnelProvider.swift` | `NEPacketTunnelProvider`：配置 TUN、启动/停止 Mihomo、上报状态 |
| `PacketTunnel/MihomoBridge.swift` | Mihomo 静态库的 C ABI 声明（gomobile / c-archive 产物） |
| `Shared/AppGroup.swift` | App Group 共享容器常量与配置读取 |
| `Entitlements/*.entitlements` | 主应用与扩展的能力声明模板 |

## 架构约束

- 业务逻辑（订阅解析、归一化、运行时配置生成、SSRF 校验）只在共享 Rust
  核心 `crates/clashedge-core` 中实现，iOS 不复制。
- 扩展只负责平台职责：TUN 设置、Mihomo 生命周期、后台运行、网络恢复。
- Mihomo 以内嵌静态库运行（iOS 禁止 fork/exec 外部进程）。

## 在 macOS 上构建

```bash
# 1. 生成 Tauri iOS 工程（需要 Xcode + iOS SDK）
cd apps/windows && npx tauri ios init

# 2. 编译共享 Rust 核心与 C ABI（aarch64-apple-ios）
#    clashedge-ffi 导出 C ABI：
#      clashedge_ffi_parse_subscription / clashedge_ffi_build_runtime_config
#      clashedge_ffi_free_string
cd ../.. && cargo build -p clashedge-ffi --release --target aarch64-apple-ios

# 3. 用 gomobile 生成 Mihomo 静态库（参考 packaging/android/mihomo-wrapper）
# 4. 把 apps/ios/ 下的 Swift 文件与 entitlements 加入生成的 Xcode 工程
# 5. 配置签名团队与 App Group 后 xcodebuild
```

## 未验证项（真实外部阻塞）

- 需要在 macOS + Xcode 上生成工程并编译（本仓库当前无 macOS runner 执行过此步骤）。
- Network Extension 需要 Apple 开发者账号与 provisioning profile。
- 真机运行、TUN 接管、DNS、节点切换均未在 iOS 上验证。
