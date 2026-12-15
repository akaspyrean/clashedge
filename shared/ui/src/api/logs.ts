
import { invoke } from "@tauri-apps/api/core";

export const logsApi = {
  start: () => invoke<void>("start_log_stream"),
  stop: () => invoke<void>("stop_log_stream"),
};