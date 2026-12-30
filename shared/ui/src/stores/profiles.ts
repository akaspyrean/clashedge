
import { defineStore } from "pinia";
import { profilesApi, type ProfileInfo } from "@/api/profiles";

export const useProfilesStore = defineStore("profiles", {
  state: () => ({
    profiles: [] as ProfileInfo[],
    loading: false,
    stale: false,
    listSequence: 0,
  }),
  getters: {
    activeProfile: (s) => s.profiles.find((p) => p.active) ?? null,
  },
  actions: {
    async list() {
      const sequence = ++this.listSequence;
      this.loading = true;
      try {
        const profiles = (await profilesApi.list()) ?? [];
        if (sequence === this.listSequence) {
          this.profiles = profiles;
          this.stale = false;
        }
      } catch {
        if (sequence === this.listSequence) this.stale = true;
      } finally {
        if (sequence === this.listSequence) this.loading = false;
      }
    },
    async create(name: string, content?: string) {
      await profilesApi.create(name, content);
      await this.list();
    },
    async remove(name: string) {
      await profilesApi.remove(name);
      await this.list();
    },
    async rename(oldName: string, newName: string) {
      await profilesApi.rename(oldName, newName);
      await this.list();
    },
    async importFromUrl(name: string, url: string, userAgent?: string) {
      await profilesApi.importFromUrl(name, url, userAgent);
      await this.list();
    },
    async importContent(name: string, content: string) {
      await profilesApi.import(name, content);
      await this.list();
    },
    exportContent: (name: string) => profilesApi.export(name),
    async refreshSubscription(name: string) {
      await profilesApi.updateProfile(name);
      await this.list();
    },
    async setUserAgent(name: string, userAgent: string | null) {
      await profilesApi.setUserAgent(name, userAgent);
      await this.list();
    },
    getContent: (name: string) => profilesApi.getContent(name),
    updateContent: (name: string, content: string) => profilesApi.updateContent(name, content),
    async setEnabled(name: string, enabled: boolean) {
      await profilesApi.setEnabled(name, enabled);
      await this.list();
    },
    async activate(name: string) {
      await profilesApi.activate(name);
      this.profiles = this.profiles.map((p) => ({
        ...p,
        active: p.name === name,
      }));
    },
  },
});
