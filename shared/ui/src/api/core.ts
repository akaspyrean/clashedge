
import { invoke } from "@tauri-apps/api/core";

export type LinkHealth = "unknown" | "healthy" | "degraded";

export interface CoreStatus {
  running: boolean;
  status: string;
  version?: string | null;
  link?: LinkHealth;
  vpn_supported?: boolean;
  vpn_running?: boolean;
  vpn_error?: string | null;
  errorMessage?: string | null;
  system_proxy_active?: boolean | null;
  tun_active?: boolean | null;
}

export const coreApi = {
  getStatus: () => invoke<CoreStatus>("get_status"),
  start: () => invoke<void>("start_core"),
  stop: () => invoke<void>("stop_core"),
  restart: () => invoke<void>("restart_core"),
  reloadConfig: () => invoke<void>("reload_config"),
};
