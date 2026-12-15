
import { invoke } from "@tauri-apps/api/core";

export interface AutoUpdateRecord {
  attempt: number;
  success: number;
  ok: boolean;
  error: string;
}

export interface AutoUpdateStatus {
  geo: AutoUpdateRecord;
  subscriptions: Record<string, AutoUpdateRecord>;
  geo_enabled: boolean;
  subscription_enabled: boolean;
}

export const updateStatusApi = {
  status: () => invoke<AutoUpdateStatus>("get_auto_update_status"),
};