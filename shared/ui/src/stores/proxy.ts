
import { defineStore } from "pinia";
import { proxyApi, type NodeHealthSummary, type ProxyGroup } from "@/api/proxy";
import { isNodePoolDegraded } from "@/utils/latency";

export const useProxyStore = defineStore("proxy", {
  state: () => ({
    groups: [] as ProxyGroup[],
    delays: {} as Record<string, number | null>,
    nodeDelays: {} as Record<string, number | undefined | null>,
    /** 节点名 -> 本地滚动可用率/延迟摘要 */
    nodeHealth: {} as Record<string, NodeHealthSummary>,
    testing: false,
    groupsStale: false,
    latencyEpoch: 0,
    testingNodes: false,
  }),
  actions: {
    suggestBetterNode(current: string, candidates: string[]): string | null {
      const candidatesWithScore = candidates
        .filter((c) => c !== current && this.nodeHealth[c])
        .filter((c) => this.nodeHealth[c].availability >= 0.8)
        .sort((a, b) => (this.nodeHealth[b].score ?? 0) - (this.nodeHealth[a].score ?? 0));
      const currentHealth = this.nodeHealth[current];
      if (!currentHealth) return null;
      // 当前节点可用率低于 70% 才考虑切换
      if (currentHealth.availability >= 0.7) return null;
      const best = candidatesWithScore[0];
      if (!best) return null;
      const improvement = (this.nodeHealth[best].score - currentHealth.score) / Math.max(1, currentHealth.score);
      if (improvement > 0.2) return best;
      return null;
    },
    getRecommendedInterval(node: string): number | null {
      return this.nodeHealth[node]?.recommended_probe_interval ?? null;
    },
    invalidateLatencies() {
      this.latencyEpoch++;
      this.nodeDelays = {};
      this.delays = {};
    },
    async loadGroups() {
      try {
        this.groups = await proxyApi.getGroups();
        this.groupsStale = false;
        await this.loadNodeHealth();
      } catch {
        this.groupsStale = true;
      }
    },
    async loadNodeHealth() {
      try {
        const summaries = await proxyApi.getNodeHealth();
        this.nodeHealth = Object.fromEntries(summaries.map((summary) => [summary.node, summary]));
      } catch {
      }
    },
    async select(group: string, proxy: string) {
      await proxyApi.select(group, proxy);
      await this.loadGroups();
    },
    async testOne(group: string) {
      const epoch = this.latencyEpoch;
      try {
        const results = await proxyApi.testLatency(group);
        const r = results[0];
        if (epoch === this.latencyEpoch) this.delays[group] = r ? r.delay : null;
      } catch {
        if (epoch === this.latencyEpoch) this.delays[group] = null;
      }
    },
    async testAll(names?: string[]) {
      if (this.testing) return;
      this.testing = true;
      try {
        const targets = names ?? this.groups.map((g) => g.name);
        await Promise.all(targets.map((name) => this.testOne(name)));
      } finally {
        this.testing = false;
      }
    },
    async testNode(name: string) {
      const epoch = this.latencyEpoch;
      try {
        const summary = await proxyApi.testNodeHealth(name);
        if (epoch === this.latencyEpoch) {
          this.nodeHealth[name] = summary;
          this.nodeDelays[name] = summary.last_available ? summary.last_latency_ms : null;
        }
      } catch {
        if (epoch === this.latencyEpoch) this.nodeDelays[name] = null;
      }
    },
    async testGroupProxies(group: string) {
      const g = this.groups.find((x) => x.name === group);
      if (!g) return;
      await this.testNodes(g.all.filter((p) => p !== "DIRECT"));
    },
    async testNodes(names: string[]) {
      if (this.testingNodes) return;
      this.testingNodes = true;
      const epoch = this.latencyEpoch;
      try {
        const nodes = [...new Set(names)];
        const CHUNK = 10;
        const testedDelays: Array<number | null | undefined> = [];
        for (let i = 0; i < nodes.length; i += CHUNK) {
          const batch = nodes.slice(i, i + CHUNK);
          await Promise.allSettled(
            batch.map(async (n) => {
              try {
                const summary = await proxyApi.testNodeHealth(n);
                if (epoch === this.latencyEpoch) {
                  this.nodeHealth[n] = summary;
                  this.nodeDelays[n] = summary.last_available ? summary.last_latency_ms : null;
                }
              } catch {
                if (epoch === this.latencyEpoch) this.nodeDelays[n] = null;
              }
            })
          );
          if (epoch !== this.latencyEpoch) return;
          for (const n of batch) testedDelays.push(this.nodeDelays[n]);
        }
        if (isNodePoolDegraded(testedDelays)) {
          try {
            await proxyApi.triggerAutoRecovery();
          } catch {
          }
        }
      } finally {
        this.testingNodes = false;
      }
    },
  },
});