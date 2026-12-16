# ClashEdge iOS

状态：**源码与 CI 构建流水线已就绪；模拟器构建由 macOS CI 验证，签名/真机未验证**。

本目录保存 iOS 端的最小原生适配源码。Tauri 2 的 Xcode 工程由
`tauri ios init` 在 macOS 上生成（`apps/client/src-tauri/gen/apple/`，不入库），
CI 随后把 `PacketTunnel` app-extension 注入生成的 XcodeGen 规格。

## 组成

| 路径 | 作用 |
| --- | --- |
| `PacketTunnel/PacketTunnelProvider.swift` | `NEPacketTunnelProvider`：配置 TUN、启动/停止 Mihomo、上报状态 |
| `PacketTunnel/MihomoBridge.swift` | Mihomo 静态库的 C ABI 声明与生命周期封装 |
| `Shared/AppGroup.swift` | App Group 共享容器常量与配置读取 |
| `Entitlements/*.entitlements` | 主应用与扩展的能力声明模板 |

## 架构约束

- 业务逻辑（订阅解析、归一化、运行时配置生成、SSRF 校验）只在共享 Rust
  核心 `crates/clashedge-core` 中实现，iOS 不复制。
- 扩展只负责平台职责：TUN 设置、Mihomo 生命周期、后台运行、网络恢复。
- Mihomo 即以静态库运行（iOS 禁止 fork/exec 外部进程），且与 Android 共用
  同一份 Go 生命周期实现：`packaging/android/mihomo-wrapper`；
  `packaging/ios/mihomo-wrapper` 只额外导出 C ABI。

## 构建流水线（macOS）

```bash
# 1. 取得 mihomo 源码（版本由 packaging/android/mihomo-wrapper/go.mod 固定）
# 2. 解析 Go 依赖
cd packaging/ios/mihomo-wrapper
go mod edit -replace github.com/metacubex/mihomo=/path/to/mihomo-source
go mod tidy

# 3. 构建 device + arm64 模拟器静态库并打包 XCFramework
../../packaging/ios/build-mihomo-xcframework.sh ../../apps/client/ios/Frameworks

# 4. 生成 Tauri iOS 工程
cd apps/client && pnpm exec tauri ios init

# 5. 注入 PacketTunnel 目标并重新生成 Xcode 工程
cargo run -p clashedge-tools --bin inject-packet-tunnel -- \
  --project-yml src-tauri/gen/apple/project.yml \
  --xcframework apps/client/ios/Frameworks/MihomoCore.xcframework
cd src-tauri/gen/apple && xcodegen generate --spec project.yml

# 6. 模拟器构建（无需签名）
cd ../../.. && pnpm exec tauri ios build --debug --target aarch64-sim --ci
```

CI 的 `ios-tauri` 作业执行以上全部步骤，并在构建后用 `nm`/`otool`
确认 `PacketTunnel.appex` 真的导出了 `clashedge_mihomo_start` 且链接了
`NetworkExtension.framework`（不是只把文件加进工程）。

## 未验证项（真实外部阻塞）

- 需要在真机上验证 TUN 接管、DNS、节点切换与后台运行（无设备）。
- Network Extension 需要 Apple 开发者账号与 provisioning profile；
  签名/App Group 配置在 CI 中只能以无签名模拟器构建验证。
- `packetFlow` 的 socket fd 提取依赖运行时行为，模拟器无真实隧道流量。
