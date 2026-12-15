// src/stores/config.ts
// 配置中心：加载 / 保存 ClashConfig，提供 kebab-case 键的 getter。
// 注意：后端 Config 使用 `#[serde(rename_all = "kebab-case")]` + general 展开，
// 因此 JSON 键是 kebab-case（如 "mixed-port"、"allow-lan"）。

import { defineStore } from "pinia";
import { configApi, type ClashConfig } from "@/api/config";
import { proxyApi } from "@/api/proxy";
import { changeLocale } from "@/i18n";

export const useConfigStore = defineStore("config", {
  state: () => ({
    config: null as ClashConfig | null,
    baseline: null as ClashConfig | null,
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
    async load() {
      this.config = await configApi.get();
      // 深拷贝基线。不能用 structuredClone：config 是 Pinia reactive proxy，
      // 结构化克隆算法明确拒绝 Proxy（DataCloneError），load() 会抛错被调用方
      // 吞掉 → 托盘/UI 联动第二次失效（刷新不到新值）。config 是纯 JSON 数据，
      // JSON 往返深拷贝足够且语义明确。
      this.baseline = JSON.parse(JSON.stringify(this.config));
      return this.config;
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
      await configApi.updateFields(patch, acknowledgeCorruptConfig);
      await this.load();
    },
    async patch(partial: Partial<ClashConfig>, acknowledgeCorruptConfig = false) {
      if (!this.config) return;
      await configApi.updateFields(partial, acknowledgeCorruptConfig);
      const next = { ...this.config, ...partial };
      this.config = next;
      if (this.baseline) {
        const base: Record<string, unknown> = this.baseline;
        for (const key of Object.keys(partial)) {
          // JSON 深拷贝（见 load() 注释：config/reactive proxy 不能用 structuredClone）
          base[key] = JSON.parse(JSON.stringify(next[key as keyof ClashConfig]));
        }
      }
    },
    /** 把已由后端确认生效的字段同步进内存与基线（不触发保存）。
     *  必须同时改基线：否则下次 save() 的差异计算会把它当成"用户改动"再提交一次。 */
    commitApplied(key: keyof ClashConfig, value: unknown) {
      if (this.config) (this.config as unknown as Record<string, unknown>)[key] = value;
      if (this.baseline) {
        (this.baseline as unknown as Record<string, unknown>)[key] = JSON.parse(JSON.stringify(value));
      }
    },
    async setProxyMode(mode: string) {
      await proxyApi.setProxyMode(mode);
      this.commitApplied("mode", mode);
    },
    async setSystemProxy(enable: boolean) {
      await proxyApi.setSystemProxy(enable);
      this.commitApplied("system-proxy", enable);
    },
    async setTunMode(enable: boolean) {
      try {
        await proxyApi.setTunMode(enable);
      } catch (e) {
        await this.load().catch(() => {});
        throw e;
      }
      if (this.config) {
        this.config.tun.enable = enable;
        if (this.baseline) this.baseline.tun.enable = enable;
      }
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
      await this.load();
      return true;
    },
    exportToFile(): Promise<string> {
      return configApi.export();
    },
    async confirmOverwriteCorrupt() {
      await configApi.confirmOverwriteCorrupt();
      await this.loadDegradedInfo();
      await this.load();
    },
    async reset() {
      await configApi.reset();
      await this.load();
    },
  },
});
