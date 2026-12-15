
import { defineStore } from "pinia";
import { updateApi, type PendingUpdate, type UpdateStatus } from "@/api/update";

export const useUpdateStore = defineStore("update", {
  state: () => ({
    status: null as UpdateStatus | null,
    staged: null as PendingUpdate | null,
    checking: false,
    downloading: false,
    chainReady: true,
  }),
  getters: {
    availableVersion: (s) => (s.status?.status === "available" ? s.status.version : ""),
    upToDate: (s) => s.status?.status === "up_to_date",
  },
  actions: {
    async loadStaged() {
      this.staged = await updateApi.staged().catch(() => null);
    },
    async loadChainReady() {
      this.chainReady = await updateApi.chainReady().catch(() => false);
    },
    async check() {
      this.checking = true;
      try {
        this.status = await updateApi.check();
      } finally {
        this.checking = false;
      }
      return this.status;
    },
    async download() {
      this.downloading = true;
      try {
        this.staged = await updateApi.download();
      } finally {
        this.downloading = false;
      }
      return this.staged;
    },
    async discard() {
      await updateApi.discard();
      this.staged = null;
    },
    restartAndApply: () => updateApi.restartAndApply(),
  },
});
