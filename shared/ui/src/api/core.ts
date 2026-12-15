// src/api/core.ts
// 核心（mihomo）命令的类型化封装

import { invoke } from "@tauri-apps/api/core";

/** 代理链路健康：由节点池巡检缓存，不产生额外探测流量。 */
export type LinkHealth = "unknown" | "healthy" | "degraded";

export interface CoreStatus {
  /** 内核已就绪并对外服务（不是"子进程存在"）。 */
  running: boolean;
  status: string;
  version?: string | null;
  /** 进程在跑但链路是否真实可用的最近结论；旧后端可能不返回。 */
  link?: LinkHealth;
  errorMessage?: string | null;
}

export const coreApi = {
  getStatus: () => invoke<CoreStatus>("get_status"),
  start: () => invoke<void>("start_core"),
  stop: () => invoke<void>("stop_core"),
  restart: () => invoke<void>("restart_core"),
  reloadConfig: () => invoke<void>("reload_config"),
};