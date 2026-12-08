// src/stores/proxy.ts
// 代理组状态：组列表、当前选择、延迟测试结果。
//
// 两类延迟分开存储：
// - delays[groupName]  —— 组延迟（GET /proxies/{group}/delay，测组当前选中节点）
// - nodeDelays[nodeName] —— 节点延迟（GET /proxies/{node}/delay，逐个测组内节点，
//   供「人工优选」手动测速选择节点使用）

import { defineStore } from "pinia";
import { proxyApi, type NodeHealthSummary, type ProxyGroup } from "@/api/proxy";
import { isNodePoolDegraded } from "@/utils/latency";

export const useProxyStore = defineStore("proxy", {
  state: () => ({
    groups: [] as ProxyGroup[],
    /** groupName -> delay(ms)，失败为 null */
    delays: {} as Record<string, number | null>,
    /** nodeName -> delay(ms)；undefined=未测，null=测过失败 */
    nodeDelays: {} as Record<string, number | undefined | null>,
    /** 节点名 -> 本地滚动可用率/延迟摘要 */
    nodeHealth: {} as Record<string, NodeHealthSummary>,
    testing: false,
    groupsStale: false,
    latencyEpoch: 0,
    /** 组内节点逐个测速中（人工优选手动测速） */
    testingNodes: false,
  }),
  actions: {
    /** T13: 智能切换 - 查找比当前节点更优的候选节点（基于后端健康摘要）。
     *  只建议切换，不自动执行；用户需在代理组面板确认。 */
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
      // 要求 20% 以上提升，避免无明显收益的切换
      if (improvement > 0.2) return best;
      return null;
    },
    /** T13: 自适应检测间隔建议（由后端计算，供 UI 提示） */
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
        // Preserve the last known-good list on a transient controller failure.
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
        // Health history is an enhancement; retain cached summaries on read failure.
      }
    },
    async select(group: string, proxy: string) {
      await proxyApi.select(group, proxy);
      await this.loadGroups();
    },
    /** 测试单个组（其当前选中节点的延迟）。 */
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
    /** 并发测试指定组；缺省为当前全部组。testing 置位后重入直接忽略（按钮 loading 已禁用）。 */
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
    /** 重新测试单个节点：三点并发探测并持久化滚动健康摘要。 */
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
    /** 手动测速：对组内所有节点（排除 DIRECT 兜底）逐一测试延迟，
     *  结果写入 nodeDelays，供节点列表展示，辅助人工挑选。
     *  分块限并发（每批 10 个）防止节点过多时一次性全量并发压垮后端；
     *  不取消旧批次，仅通过 testingNodes 标志防重入。 */
    async testGroupProxies(group: string) {
      const g = this.groups.find((x) => x.name === group);
      if (!g) return;
      await this.testNodes(g.all.filter((p) => p !== "DIRECT"));
    },
    /** 批量测速指定节点（去重）：分块限并发（每批 10 个）防止一次性全量并发压垮后端；
     *  testingNodes 标志防重入。
     *  自愈：仅在全部节点测速失败时触发（高延迟不等同于节点失效），
     *  通知后端刷新「节点数据」与「地理数据/规则」。
     */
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
        // 节点池整体不可用（全超时 / 全异常慢）→ 立即触发两类数据自愈更新
        if (isNodePoolDegraded(testedDelays)) {
          try {
            await proxyApi.triggerAutoRecovery();
          } catch {
            // 自愈失败不影响测速结果
          }
        }
      } finally {
        this.testingNodes = false;
      }
    },
  },
});