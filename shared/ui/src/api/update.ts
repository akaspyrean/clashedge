
import { invoke } from "@tauri-apps/api/core";

export interface UpdateManifest {
  version: string;
  url: string;
  sha256: string;
  notes?: string;
  released_at?: number;
}

export type UpdateStatus =
  | { status: "up_to_date"; current: string }
  | ({ status: "available"; current: string } & UpdateManifest);

export interface PendingUpdate {
  version: string;
  zip_path: string;
  sha256: string;
}

export const updateApi = {
  check(): Promise<UpdateStatus> {
    return invoke("check_update");
  },
  chainReady(): Promise<boolean> {
    return invoke("update_chain_ready");
  },
  download(): Promise<PendingUpdate> {
    return invoke("download_update");
  },
  staged(): Promise<PendingUpdate | null> {
    return invoke("get_staged_update");
  },
  discard(): Promise<void> {
    return invoke("discard_staged_update");
  },
  restartAndApply(): Promise<void> {
    return invoke("restart_and_apply_update");
  },
};