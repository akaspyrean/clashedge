
import { invoke } from "@tauri-apps/api/core";

export interface RuleInfo {
  type: string;
  payload: string;
  proxy: string;
}

export const rulesApi = {
  list: () => invoke<RuleInfo[]>("get_rules"),
};