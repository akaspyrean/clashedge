
import { defineStore } from "pinia";
import { coreApi, type CoreStatus } from "@/api/core";

const IDLE: CoreStatus = {
  running: false,
  status: "stopped",
  version: null,
  link: "unknown",
  vpn_supported: false,
  vpn_running: false,
  vpn_error: null,
  errorMessage: null,
};

export const useCoreStore = defineStore("core", {
  state: () => ({
    status: { ...IDLE } as CoreStatus,
    statusAvailable: false,
    starting: false,
    stopping: false,
    refreshSequence: 0,
  }),
  actions: {
    async refresh() {
      const sequence = ++this.refreshSequence;
      try {
        const status = await coreApi.getStatus();
        if (sequence === this.refreshSequence) {
          this.status = status;
          this.statusAvailable = true;
        }
      } catch {
        if (sequence === this.refreshSequence) this.statusAvailable = false;
        return this.status;
      }
      return this.status;
    },
    async start() {
      this.starting = true;
      try {
        await coreApi.start();
      } finally {
        this.starting = false;
        await this.refresh().catch(() => {});
      }
    },
    async stop() {
      this.stopping = true;
      try {
        await coreApi.stop();
      } finally {
        this.stopping = false;
        await this.refresh().catch(() => {});
      }
    },
    async restart() {
      try {
        await coreApi.restart();
      } finally {
        await this.refresh().catch(() => {});
      }
    },
    async reload() {
      try {
        await coreApi.reloadConfig();
      } finally {
        await this.refresh().catch(() => {});
      }
    },
  },
});
