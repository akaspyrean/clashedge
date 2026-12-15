
import { defineStore } from "pinia";
import { utilApi } from "@/api/util";

export const useAppStore = defineStore("app", {
  state: () => ({
    version: "",
    locales: [] as string[],
    autostart: false,
  }),
  actions: {
    async init() {
      try {
        this.version = await utilApi.appVersion();
      } catch {
        this.version = "";
      }
      try {
        this.locales = await utilApi.locales();
      } catch {
        this.locales = ["zh-CN", "en-US"];
      }
    },
    async setAutostart(enable: boolean) {
      await utilApi.setAutostart(enable);
      this.autostart = enable;
    },
    openDataDir: () => utilApi.openDataDir(),
    async loadAutostart() {
      try {
        this.autostart = await utilApi.getAutostart();
      } catch {
        this.autostart = false;
      }
    },
  },
});
