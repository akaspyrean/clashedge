// src/api/backup.ts
// 完整备份 / 恢复：订阅文件 + 设置 + 启用集合。
// 文件选择与路径处理全部在 Rust 侧完成，WebView 只拿到备份内容。

import { invoke } from "@tauri-apps/api/core";

export const backupApi = {
  /** 导出备份到数据目录，返回写入的文件路径。 */
  export: () => invoke<string>("export_backup"),
  /** 弹出系统文件对话框读取 .json 备份；用户取消返回 null。 */
  pick: () => invoke<string | null>("pick_backup_file"),
  /** 恢复备份（会重载内核）。 */
  import: (json: string) => invoke<void>("import_backup", { json }),
};
