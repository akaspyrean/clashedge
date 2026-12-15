
import { defineStore } from "pinia";
import { markRaw } from "vue";
import { connectionsApi, type ConnectionInfo } from "@/api/connections";

export function pollIntervalFor(count: number): number {
  if (count < 200) return 2000;
  if (count < 1000) return 3000;
  if (count < 5000) return 5000;
  return 8000;
}

export const RATE_WINDOW = 60;
const RATE_GAP_RESET_SECONDS = 20;

export const useConnectionsStore = defineStore("connections", {
  state: () => ({
    connections: [] as ConnectionInfo[],
    count: 0,
    truncated: false,
    downloadTotal: 0,
    uploadTotal: 0,
    rateDown: [] as number[],
    rateUp: [] as number[],
    lastSample: null as { at: number; down: number; up: number } | null,
  }),
  actions: {
    async refresh() {
      const data = await connectionsApi.list();
      const all = data.connections ?? [];
      this.count = data.total ?? all.length;
      this.truncated = data.truncated ?? false;
      this.connections = all.map(markRaw);
      this.downloadTotal = data.download_total ?? 0;
      this.uploadTotal = data.upload_total ?? 0;
      this.recordRate(this.downloadTotal, this.uploadTotal, Date.now());
    },
    recordRate(down: number, up: number, at: number) {
      const last = this.lastSample;
      this.lastSample = { at, down, up };
      if (!last || at <= last.at) return;
      const dt = (at - last.at) / 1000;
      if (dt > RATE_GAP_RESET_SECONDS) {
        this.rateDown = [];
        this.rateUp = [];
        return;
      }
      const rd = down >= last.down ? (down - last.down) / dt : 0;
      const ru = up >= last.up ? (up - last.up) / dt : 0;
      const n = Math.min(RATE_WINDOW, Math.max(1, Math.round(dt)));
      this.rateDown = [...this.rateDown, ...Array<number>(n).fill(rd)].slice(-RATE_WINDOW);
      this.rateUp = [...this.rateUp, ...Array<number>(n).fill(ru)].slice(-RATE_WINDOW);
    },
    closeAll: () => connectionsApi.closeAll(),
  },
});
