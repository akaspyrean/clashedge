// src/api/config.ts
// 配置命令的类型化封装。
// 注意：后端 Config 模型使用 `#[serde(rename_all = "kebab-case")]`，
// `general` 与 `proxy` 均被 `#[serde(flatten)]` 展开到顶层，
// 所以 JSON 键是 kebab-case，且 external-controller / secret 位于顶层。
// `proxy_mode` 字段在模型上 `#[serde(rename = "mode", alias = "proxy-mode")]`，
// 因此 JSON 键是 `mode`（旧键 "proxy-mode" 仅作后端 alias 兼容）；
// `system_proxy` 是应用级字段（托盘系统代理开关的真实状态），键为 "system-proxy"，
// 前端任何整包保存（update_config）都必须携带它，否则会被后端默认值覆盖。
// `secret` 字段由后端脱敏为 "********"（真实密钥仅存后端，Rust 调用
// mihomo API 时直接读共享配置 Arc 做 Bearer 鉴权）。前端回传脱敏值时后端
// 保留现有真实密钥不轮换。

import { invoke } from "@tauri-apps/api/core";

export interface TunConfig {
  enable: boolean;
  stack: string;
  "auto-route": boolean;
  "auto-detect-interface": boolean;
  "interface-name"?: string | null;
  "strict-route"?: boolean;
  "endpoint-independent-nat"?: boolean;
  "dns-hijack"?: string[];
}

export interface DnsConfig {
  enable: boolean;
  listen: string;
  ipv6: boolean;
  "enhanced-mode": string;
  "fake-ip-range": string;
  "fake-ip-filter": string[];
  "default-nameserver": string[];
  nameserver: string[];
}

export interface AdvancedConfig {
  "geoip-url": string;
  "geosite-url": string;
  "tcp-concurrent": boolean;
  "unified-delay": boolean;
}

export interface ClashConfig {
  "mixed-port": number;
  "allow-lan": boolean;
  "bind-address"?: string | null;
  "lan-allowed-ips"?: string[];
  "log-level": string;
  ipv6: boolean;
  "geodata-mode": string;
  "geo-auto-update": boolean;
  "auto-update-subscription": boolean;
  "auto-check-update": boolean;
  sniffer: boolean;
  "per-app": { mode: string; packages: string[] };
  "find-process-mode": string;
  mode: string;
  profile: string;
  "system-proxy": boolean;
  "external-controller": string;
  secret: string;
  tun: TunConfig;
  dns: DnsConfig;
  advanced: AdvancedConfig;
  locale: string;
  "rule-providers": Record<string, unknown>;
}

export const configApi = {
  get: () => invoke<ClashConfig>("get_config"),
  getConfigDegraded: () =>
    invoke<{
      degraded: boolean;
      backup_file: string | null;
      message: string;
    }>("get_config_degraded"),
  update: (config: ClashConfig, acknowledgeCorruptConfig?: boolean) =>
    invoke<void>("update_config", { config, acknowledgeCorruptConfig }),
  updateFields: (patch: Record<string, unknown>, acknowledgeCorruptConfig?: boolean) =>
    invoke<void>("update_config_fields", { patch, acknowledgeCorruptConfig }),
  confirmOverwriteCorrupt: () => invoke<void>("confirm_overwrite_corrupt_config"),
  reset: () => invoke<void>("reset_config"),
  export: () => invoke<string>("export_config"),
  import: (yaml: string) => invoke<void>("import_config", { yaml }),
  pickImportFile: () => invoke<string | null>("pick_import_file"),
};