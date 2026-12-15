
import { defineStore } from "pinia";
import { updateStatusApi, type AutoUpdateStatus } from "@/api/updateStatus";

export const useUpdateStatusStore = defineStore("updateStatus", {
  state: () => ({
    status: null as AutoUpdateStatus | null,
    loading: false,
  }),
  actions: {
    async refresh() {
      this.loading = true;
      try {
        this.status = await updateStatusApi.status();
      } catch {
        this.status = null;
      } finally {
        this.loading = false;
      }
    },
  },
});
