
import { invoke } from "@tauri-apps/api/core";

export interface ConnectionInfo {
  id: string;
  host: string;
  network: string;
  type: string;
  rule: string;
  upload: number;
  download: number;
  start: number | string;
  chains: string[];
}

export interface ConnectionsSummary {
  download_total: number;
  upload_total: number;
  total: number;
  truncated: boolean;
  connections: ConnectionInfo[];
}

export const connectionsApi = {
  list: () => invoke<ConnectionsSummary>("get_connections"),
  closeAll: () => invoke<void>("close_all_connections"),
};