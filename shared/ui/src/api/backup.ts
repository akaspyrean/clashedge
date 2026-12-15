
import { invoke } from "@tauri-apps/api/core";

export const backupApi = {
  export: () => invoke<string>("export_backup"),
  pick: () => invoke<string | null>("pick_backup_file"),
  import: (json: string) => invoke<void>("import_backup", { json }),
};
