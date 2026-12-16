# ClashEdge client

共享 Tauri 2 客户端源码（Windows / Android / iOS 共用，Lightweight / Portable）。**项目总览、目录结构与构建/打包说明见仓库根目录 [`README.md`](../../README.md)。**

```text
src-tauri/src/  # Rust 后端（commands / config / core / proxy / geodata / tray / util）
ios/            # iOS 原生扩展源码（PacketTunnel / Entitlements / Shared）
```

共享前端（Vue 3）位于仓库 `shared/ui/`。
