// 注意：后端 Config 模型使用 `#[serde(rename_all = "kebab-case")]`，
// 前端任何整包保存（update_config）都必须携带它，否则会被后端默认值覆盖。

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
  "nameserver-policy"?: Record<string, string | string[]>;
  "proxy-server-nameserver"?: string[];
  "doh-endpoints"?: string[];
  "disable-doh"?: boolean;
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
  "kill-switch": boolean;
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