// 注意：后端 Config 使用 `#[serde(rename_all = "kebab-case")]` + general 展开，

import { defineStore } from "pinia";
import { configApi, type ClashConfig } from "@/api/config";
import { proxyApi } from "@/api/proxy";
import { changeLocale } from "@/i18n";

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

export const useConfigStore = defineStore("config", {
  state: () => ({
    config: null as ClashConfig | null,
    baseline: null as ClashConfig | null,
    loadSequence: 0,
    writeSequence: 0,
    pendingWrites: [] as Array<{ id: number; fields: Partial<ClashConfig> }>,
    loadError: false,
    /** P0 降级模式：config.yaml 损坏且迁移失败时后端以默认配置运行。UI 必须
     *  明确告知用户并阻止无确认的普通保存（后端同时二次拦截）。 */
    degraded: false,
    degradedBackupFile: null as string | null,
    degradedMessage: "",
  }),
  getters: {
    mixedPort: (s) => s.config?.["mixed-port"] ?? 7890,
    allowLan: (s) => s.config?.["allow-lan"] ?? false,
    logLevel: (s) => s.config?.["log-level"] ?? "error",
    proxyMode: (s) => s.config?.mode ?? "rule",
    systemProxy: (s) => s.config?.["system-proxy"] ?? false,
    locale: (s) => s.config?.locale ?? "zh-CN",
    tunEnabled: (s) => s.config?.tun?.enable ?? false,
    activeProfile: (s) => s.config?.profile ?? "DIRECT",
  },
  actions: {
    async load(preserveDraft = true) {
      const sequence = ++this.loadSequence;
      try {
        const config = await configApi.get();
        if (sequence === this.loadSequence) {
          const current = this.config;
          const baseline = this.baseline;
          if (preserveDraft && current && baseline) {
            const merged = { ...config };
            for (const key of Object.keys(current) as (keyof ClashConfig)[]) {
              const localValue = current[key];
              const baseValue = baseline[key];
              const remoteValue = config[key];
              if (isRecord(localValue) && isRecord(baseValue) && isRecord(remoteValue)) {
                const localRecord = localValue as Record<string, unknown>;
                const baseRecord = baseValue as Record<string, unknown>;
                const nested: Record<string, unknown> = { ...remoteValue };
                for (const child of Object.keys(localRecord)) {
                  const localChild = localRecord[child];
                  const pendingChanged = this.pendingWrites.some((write) => {
                    const submitted = write.fields[key] as Record<string, unknown> | undefined;
                    return (
                      isRecord(submitted) &&
                      child in submitted &&
                      JSON.stringify(localChild) !== JSON.stringify(submitted[child])
                    );
                  });
                  if (
                    JSON.stringify(localChild) !== JSON.stringify(baseRecord[child]) ||
                    pendingChanged
                  ) {
                    nested[child] = localChild;
                  }
                }
                (merged as Record<string, unknown>)[key] = nested;
              } else {
                const pendingChanged = this.pendingWrites.some(
                  (write) =>
                    key in write.fields &&
                    JSON.stringify(localValue) !== JSON.stringify(write.fields[key]),
                );
                if (
                  JSON.stringify(localValue) !== JSON.stringify(baseValue) ||
                  pendingChanged
                ) {
                  (merged as Record<string, unknown>)[key] = localValue;
                }
              }
            }
            this.config = merged;
          } else {
            this.config = config;
          }
          this.baseline = JSON.parse(JSON.stringify(config));
          this.loadError = false;
        }
        return this.config;
      } catch (error) {
        if (sequence === this.loadSequence) this.loadError = true;
        throw error;
      }
    },
    async loadDegradedInfo() {
      try {
        const info = await configApi.getConfigDegraded();
        this.degraded = info.degraded;
        this.degradedBackupFile = info.backup_file;
        this.degradedMessage = info.message;
      } catch {
        this.degraded = false;
        this.degradedBackupFile = null;
        this.degradedMessage = "";
      }
      return this.degraded;
    },
    diffFromBaseline(): Partial<ClashConfig> {
      const patch: Partial<ClashConfig> = {};
      if (!this.config || !this.baseline) return patch;
      for (const key of Object.keys(this.config) as (keyof ClashConfig)[]) {
        const cur = this.config[key];
        const base = this.baseline[key];
        const same =
          JSON.stringify(cur) === JSON.stringify(base);
        if (!same) {
          (patch as Record<string, unknown>)[key] = cur;
        }
      }
      return patch;
    },
    async save(acknowledgeCorruptConfig = false) {
      if (!this.config) return;
      const patch = this.diffFromBaseline();
      if (Object.keys(patch).length === 0) return;
      await this.patch(patch, acknowledgeCorruptConfig);
    },
    async patch(partial: Partial<ClashConfig>, acknowledgeCorruptConfig = false) {
      if (!this.config) return;
      const submitted = JSON.parse(JSON.stringify(partial)) as Partial<ClashConfig>;
      const before = JSON.parse(JSON.stringify(this.config)) as ClashConfig;
      const id = ++this.writeSequence;
      this.pendingWrites.push({ id, fields: submitted });
      const current = this.config as unknown as Record<string, unknown>;
      const saved = submitted as unknown as Record<string, unknown>;
      for (const key of Object.keys(saved)) {
        current[key] = JSON.parse(JSON.stringify(saved[key]));
      }
      try {
        await configApi.updateFields(submitted, acknowledgeCorruptConfig);
      } catch (error) {
        const prior = before as unknown as Record<string, unknown>;
        const latest = this.config as unknown as Record<string, unknown> | null;
        if (!latest) {
          this.pendingWrites = this.pendingWrites.filter((write) => write.id !== id);
          throw error;
        }
        for (const key of Object.keys(saved)) {
          if (isRecord(latest[key]) && isRecord(saved[key]) && isRecord(prior[key])) {
            const restored = { ...latest[key] };
            for (const child of Object.keys(saved[key])) {
              if (JSON.stringify(restored[child]) === JSON.stringify(saved[key][child])) {
                restored[child] = prior[key][child];
              }
            }
            latest[key] = restored;
          } else if (JSON.stringify(latest[key]) === JSON.stringify(saved[key])) {
            latest[key] = JSON.parse(JSON.stringify(prior[key]));
          }
        }
        this.pendingWrites = this.pendingWrites.filter((write) => write.id !== id);
        this.loadSequence += 1;
        await this.load().catch(() => {});
        throw error;
      }
      this.loadSequence += 1;
      if (this.config && this.baseline) {
        const base = this.baseline as unknown as Record<string, unknown>;
        for (const key of Object.keys(saved)) {
          base[key] = JSON.parse(JSON.stringify(saved[key]));
        }
      }
      this.pendingWrites = this.pendingWrites.filter((write) => write.id !== id);
      await this.load().catch(() => {});
    },
    async reloadDiscardingDraft() {
      this.loadSequence += 1;
      this.config = null;
      this.baseline = null;
      await this.load(false).catch(() => {});
    },
    /** 把已由后端确认生效的字段同步进内存与基线（不触发保存）。
     *  必须同时改基线：否则下次 save() 的差异计算会把它当成"用户改动"再提交一次。 */
    commitApplied(key: keyof ClashConfig, value: unknown) {
      this.loadSequence += 1;
      if (this.config) (this.config as unknown as Record<string, unknown>)[key] = value;
      if (this.baseline) {
        (this.baseline as unknown as Record<string, unknown>)[key] = JSON.parse(JSON.stringify(value));
      }
    },
    async setProxyMode(mode: string) {
      await proxyApi.setProxyMode(mode);
      this.commitApplied("mode", mode);
      await this.load().catch(() => {});
    },
    async setSystemProxy(enable: boolean) {
      await proxyApi.setSystemProxy(enable);
      this.commitApplied("system-proxy", enable);
      const { useCoreStore } = await import("@/stores/core");
      await Promise.all([this.load().catch(() => {}), useCoreStore().refresh()]);
    },
    async setTunMode(enable: boolean) {
      try {
        await proxyApi.setTunMode(enable);
      } catch (e) {
        await this.load().catch(() => {});
        throw e;
      }
      this.loadSequence += 1;
      if (this.config) this.config.tun.enable = enable;
      if (this.baseline) this.baseline.tun.enable = enable;
      const { useCoreStore } = await import("@/stores/core");
      await Promise.all([this.load().catch(() => {}), useCoreStore().refresh()]);
    },
    async refreshProxyState() {
      const { useCoreStore } = await import("@/stores/core");
      await Promise.all([this.load(), useCoreStore().refresh()]);
    },
    async setLocale(locale: string) {
      try {
        await this.patch({ locale });
        await changeLocale(locale);
      } catch (e) {
        await this.load().catch(() => {});
        throw e;
      }
    },
    async importFromFile(): Promise<boolean> {
      const content = await configApi.pickImportFile();
      if (content === null) return false;
      await configApi.import(content);
      await this.reloadDiscardingDraft();
      return true;
    },
    exportToFile(): Promise<string> {
      return configApi.export();
    },
    async confirmOverwriteCorrupt() {
      await configApi.confirmOverwriteCorrupt();
      await this.loadDegradedInfo();
      await this.reloadDiscardingDraft();
    },
    async reset() {
      await configApi.reset();
      await this.reloadDiscardingDraft();
    },
  },
});
