<!-- src/views/ProxiesView.vue - 代理：策略组列表 + 节点格（主从双栏）
     - 左栏单一平铺列表（扶梯出行→人工智能→影音视听→自动优选→人工优选）
     - 右栏：选中组的节点格 + 搜索
     - 自动优选（URLTest）组节点格只读：由测速自动选择 -->
<script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import CeEmpty from "@/components/ui/CeEmpty.vue";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { ArrowDownUp, Search, Zap } from "@lucide/vue";
import type { ProxyGroup } from "@/api/proxy";
import CeNodeTile from "@/components/ui/CeNodeTile.vue";
import CeSegmented from "@/components/ui/CeSegmented.vue";
import { useAction } from "@/composables/useAction";
import { useAdaptiveProbe } from "@/composables/useAdaptiveProbe";
import { useNodeRetest } from "@/composables/useNodeRetest";
import { resolveGroupId, sortRuleGroups } from "@/constants/groups";
import { getRegionFlag } from "@/utils/format";
import { useConfigStore } from "@/stores/config";
import { useCoreStore } from "@/stores/core";
import { useProxyStore } from "@/stores/proxy";

const { t } = useI18n();
const proxyStore = useProxyStore();
const configStore = useConfigStore();
const coreStore = useCoreStore();

const select = useAction();
const modeAction = useAction();
const { testing: testingNodes, retest: onRetest } = useNodeRetest();

const modeOptions = computed(() =>
  ["rule", "global", "direct"].map((m) => ({ value: m, label: t(`tray.mode_${m}`) })),
);
const onModeChange = (mode: string) => modeAction.run(() => configStore.setProxyMode(mode));

const visibleGroups = computed<ProxyGroup[]>(() => {
  const mode = configStore.proxyMode;
  if (mode === "global") return proxyStore.groups.filter((g) => resolveGroupId(g.name) === "global");
  if (mode === "direct") return [];
  return sortRuleGroups(proxyStore.groups);
});

const selectedName = ref<string | null>(null);
/** 默认落地人工优选（可交互的真实节点格）；无该组时回退列表首组。 */
const current = computed(
  () =>
    visibleGroups.value.find((g) => g.name === selectedName.value) ??
    visibleGroups.value.find((g) => resolveGroupId(g.name) === "manual") ??
    visibleGroups.value[0],
);
const isAuto = (g: ProxyGroup) => resolveGroupId(g.name) === "auto" || g.type === "URLTest";
const isLeaf = (g: ProxyGroup) => ["manual", "auto"].includes(resolveGroupId(g.name));
const readonlyGroup = computed(() => (current.value ? isAuto(current.value) : false));

// ---- 自适应探测 ----
// 页面可见且内核运行时，按后端健康摘要给出的间隔探测当前生效节点：
// 稳定节点 300s、正常 120s、异常 30s。自动优选组由 Mihomo 自己测速，不重复探测。
const pageVisible = ref(document.visibilityState === "visible");
const proxyReady = ref(false);
const probeTarget = computed(() => {
  const g = current.value;
  if (!g || isAuto(g)) return null;
  return g.now || null;
});
useAdaptiveProbe({
  node: () => probeTarget.value,
  enabled: () => coreStore.status.running && pageVisible.value && proxyReady.value,
  intervalSec: (node) => proxyStore.getRecommendedInterval(node) ?? 120,
  ageMs: (node) => {
    const tested = proxyStore.nodeHealth[node]?.last_tested_at_ms;
    return tested ? Math.max(0, Date.now() - tested) : Infinity;
  },
  probe: async (node) => {
    await proxyStore.testNode(node);
  },
});
function onVisibilityChange() {
  pageVisible.value = document.visibilityState === "visible";
}

function nodesOf(g: ProxyGroup): string[] {
  return isLeaf(g) ? g.all.filter((p) => p !== "DIRECT") : g.all;
}

function delayFor(name: string): number | null | undefined {
  const d = proxyStore.nodeDelays[name];
  if (d !== undefined) return d;
  return name in proxyStore.delays ? proxyStore.delays[name] : undefined;
}

// ---- 搜索 ----
const query = ref("");
const searchInput = ref<HTMLInputElement | null>(null);

const groupNodes = computed(() => (current.value ? nodesOf(current.value) : []));
const selectedRegion = ref<string>("ALL");

watch(
  () => current.value?.name,
  () => {
    query.value = "";
    selectedRegion.value = "ALL";
  },
);

const availableRegions = computed(() => {
  const g = current.value;
  if (!g) return [];
  const regions = g.regions ?? {};
  const counts: Record<string, number> = {};
  for (const name of groupNodes.value) {
    if (name === "DIRECT" || name === "REJECT" || ["manual", "auto"].includes(resolveGroupId(name))) continue;
    const r = regions[name] || "其它";
    counts[r] = (counts[r] || 0) + 1;
  }
  return Object.entries(counts)
    .sort((a, b) => b[1] - a[1])
    .map(([name, count]) => ({
      name,
      count,
      flag: getRegionFlag(name),
    }));
});

// ---- 排序：延迟（默认）/ 健康评分 / 名称 ----
const sortMode = ref<"delay" | "health" | "name">("delay");
const sortTitle = computed(() =>
  t(
    sortMode.value === "delay"
      ? "proxies.sort_latency"
      : sortMode.value === "health"
        ? "proxies.sort_health"
        : "proxies.sort_name",
  ),
);
function toggleSort() {
  sortMode.value = sortMode.value === "delay" ? "health" : sortMode.value === "health" ? "name" : "delay";
}

const tiles = computed(() => {
  const g = current.value;
  if (!g) return [];
  const q = query.value.trim().toLowerCase();
  const regions = g.regions ?? {};
  return groupNodes.value
    .filter((n) => (q ? n.toLowerCase().includes(q) : true))
    .filter((n) => {
      if (selectedRegion.value === "ALL") return true;
      if (n === "DIRECT" || n === "REJECT" || ["manual", "auto"].includes(resolveGroupId(n))) return true;
      const r = regions[n] || "其它";
      return r === selectedRegion.value;
    })
    .map((name) => {
      const d = delayFor(name);
      const health = proxyStore.nodeHealth[name];
      return {
        name,
        ms: d ?? null,
        timeout: d === null,
        testing: testingNodes.value.has(name),
        selected: g.now === name,
        region: regions[name],
        healthScore: health?.score,
        healthTitle: health
          ? t("proxies.health_summary", {
              score: Math.round(health.score),
              availability: Math.round(health.availability * 100),
              sessions: health.sessions,
            })
          : undefined,
      };
    })
    .sort((a, b) => {
      if (sortMode.value === "name") return a.name.localeCompare(b.name);
      if (sortMode.value === "health") {
        const scoreDiff = (b.healthScore ?? -1) - (a.healthScore ?? -1);
        if (scoreDiff !== 0) return scoreDiff;
      }
      const ka = a.ms !== null && a.ms > 0 ? a.ms : Infinity;
      const kb = b.ms !== null && b.ms > 0 ? b.ms : Infinity;
      return ka - kb;
    });
});

/** 选中节点：带 in-flight 守卫 + 失败提示。 */
const onSelectNode = (name: string) => {
  const g = current.value;
  return g && select.run(() => proxyStore.select(g.name, name));
};

async function onTestAll() {
  const names = visibleGroups.value
    .flatMap((g) => nodesOf(g).filter((n) => !proxyStore.groups.some((x) => x.name === n) && n !== "REJECT"));
  // Avoid piling the group requests on top of the node probe batch.
  await proxyStore.testAll(visibleGroups.value.map((g) => g.name));
  await proxyStore.testNodes(names);
}
const testingAll = computed(() => proxyStore.testing || proxyStore.testingNodes);

function onKeydown(e: KeyboardEvent) {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    searchInput.value?.focus();
    searchInput.value?.select();
  }
}

// ---- 首次启动：人工优选默认选中延迟最低节点（一次性） ----
// 规格：人工优选默认=全网延迟最低节点、可手动改。仅首次导入/启动后自动跑一次
// 全量测速并选到最低延迟者；完成后打持久化标记，此后永不覆盖用户手动选择。
// P2 修复：标记按 profile 作用域存储，切换 profile 后可各自初始化一次。
function manualDefaultKey(profileName: string): string {
  return `ce:manual-default:v1:${profileName}`;
}
let manualDefaultRunning = false;

async function initManualDefault() {
  if (manualDefaultRunning) return;
  const profileName = configStore.activeProfile;
  if (localStorage.getItem(manualDefaultKey(profileName))) return;
  if (!coreStore.status.running) return;
  const manual = proxyStore.groups.find((g) => resolveGroupId(g.name) === "manual");
  const manualNodes = manual ? manual.all.filter((n) => n !== "DIRECT") : [];
  if (!manual || manualNodes.length === 0) return;
  if (proxyStore.testingNodes) return;
  manualDefaultRunning = true;
  let completed = false;
  const before = manual.now;
  try {
    const names = [
      ...new Set(
        visibleGroups.value
          .filter((g) => ["manual", "auto"].includes(resolveGroupId(g.name)))
          .flatMap((g) => nodesOf(g)),
      ),
    ];
    await proxyStore.testNodes(names);
    await proxyStore.loadGroups();
    const fresh = proxyStore.groups.find((g) => resolveGroupId(g.name) === "manual");
    if (configStore.activeProfile !== profileName || !fresh) return;
    // A user selection supersedes automatic initialization.
    if (fresh.now !== before) {
      completed = true;
      return;
    }
    let best: string | null = null;
    let bestMs = Infinity;
    for (const n of manualNodes) {
      const d = proxyStore.nodeDelays[n];
      if (typeof d === "number" && d > 0 && d < bestMs) {
        bestMs = d;
        best = n;
      }
    }
    if (best) {
      if (best !== fresh.now) await proxyStore.select(fresh.name, best);
      completed = true;
    }
  } catch {
    // Do not permanently mark an unsuccessful test as complete.
  } finally {
    if (completed) localStorage.setItem(manualDefaultKey(profileName), "1");
    manualDefaultRunning = false;
  }
}

watch(
  () => configStore.activeProfile,
  () => proxyStore.invalidateLatencies(),
);

function afterGroupsLoaded() {
  proxyReady.value = true;
  void initManualDefault();
}

onMounted(() => {
  void proxyStore.loadGroups().then(afterGroupsLoaded);
  window.addEventListener("keydown", onKeydown);
  document.addEventListener("visibilitychange", onVisibilityChange);
});
onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  document.removeEventListener("visibilitychange", onVisibilityChange);
});

watch(
  () => coreStore.status.running,
  (running) => {
    if (running) void proxyStore.loadGroups().then(afterGroupsLoaded);
  },
);
</script>

<template>
  <div class="page">
    <div class="proxy-toolbar">
      <CeSegmented
        :model-value="configStore.proxyMode"
        :options="modeOptions"
        :ariaLabel="$t('general.proxy_mode')"
        @update:model-value="(v) => onModeChange(String(v))"
      />
      <span class="toolbar-spacer"></span>
      <label class="search-box">
        <Search :size="16" :stroke-width="1.75" aria-hidden="true" />
        <input
          ref="searchInput"
          v-model="query"
          type="search"
          :placeholder="$t('proxies.search_placeholder')"
          :aria-label="$t('proxies.search_placeholder')"
        />
      </label>
    </div>

    <CeEmpty
      v-if="visibleGroups.length === 0"
      class="proxy-empty"
      :description="
        configStore.proxyMode === 'direct'
          ? $t('proxies.direct_hint')
          : coreStore.status.running
            ? $t('proxies.empty')
            : $t('proxies.core_not_running')
      "
    />

    <div v-else class="split">
      <nav class="group-list" :aria-label="$t('proxies.groups_label')">
        <button
          v-for="g in visibleGroups"
          :key="g.name"
          type="button"
          class="group-row"
          :class="{ 'is-active': g.name === current?.name }"
          :aria-current="g.name === current?.name ? 'true' : undefined"
          @click="selectedName = g.name"
        >
          <span class="group-name">{{ g.name }}</span>
          <!-- 当前节点同行右侧：不设 max-width 吃满剩余栏宽，超长省略号 + title 悬停看全名 -->
          <span v-if="g.now" class="group-now" :title="g.now">{{ g.now }}</span>
        </button>
      </nav>

      <section v-if="current" class="ce-card detail" :aria-label="current.name">
        <div class="detail-head">
          <h3 class="detail-title">{{ current.name }}</h3>
          <span class="detail-meta">{{ $t("proxies.node_count", { n: groupNodes.length }) }}</span>
          <span class="detail-actions">
            <CeButton
              class="icon-btn"
              :title="sortTitle"
              :aria-label="sortTitle"
              @click="toggleSort"
            >
              <ArrowDownUp :size="18" :stroke-width="1.75" aria-hidden="true" />
            </CeButton>
            <CeButton type="primary" :loading="testingAll" @click="onTestAll">
              <Zap :size="16" :stroke-width="1.75" aria-hidden="true" />{{ $t("proxies.test_all") }}
            </CeButton>
          </span>
        </div>

        <!-- 地区快捷筛选药丸栏 -->
        <div v-if="availableRegions.length > 1" class="region-pills" role="tablist">
          <button
            type="button"
            class="region-pill"
            :class="{ 'is-active': selectedRegion === 'ALL' }"
            @click="selectedRegion = 'ALL'"
          >
            全部 ({{ groupNodes.length }})
          </button>
          <button
            v-for="reg in availableRegions"
            :key="reg.name"
            type="button"
            class="region-pill"
            :class="{ 'is-active': selectedRegion === reg.name }"
            @click="selectedRegion = reg.name"
          >
            <span v-if="reg.flag" class="pill-flag" aria-hidden="true">{{ reg.flag }}</span>
            {{ reg.name }} ({{ reg.count }})
          </button>
        </div>

        <p v-if="readonlyGroup" class="note">{{ $t("proxies.auto_readonly") }}</p>

        <div v-if="tiles.length" class="tile-grid">
          <CeNodeTile
            v-for="n in tiles"
            :key="n.name"
            :name="n.name"
            :ms="n.ms"
            :timeout="n.timeout"
            :testing="n.testing"
            :selected="n.selected"
            :readonly="readonlyGroup"
            :region="n.region"
            :health-score="n.healthScore"
            :health-title="n.healthTitle"
            @select="onSelectNode(n.name)"
            @retest="onRetest(n.name)"
          />
        </div>
        <p v-else class="note">{{ $t("proxies.no_match") }}</p>
      </section>
    </div>
  </div>
</template>

<style scoped>
.proxy-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--ce-space-3);
  margin-bottom: var(--ce-space-5);
}

.toolbar-spacer {
  flex: 1;
}

.search-box {
  display: flex;
  align-items: center;
  gap: var(--ce-space-2);
  width: 260px;
  height: var(--ce-control-h);
  padding: 0 var(--ce-space-3);
  border: 1px solid transparent;
  border-radius: var(--ce-radius-md);
  background: var(--ce-fill-soft);
  color: var(--ce-text-tertiary);
}

.search-box:focus-within {
  border-color: var(--ce-accent-bg);
  background: var(--ce-bg-surface);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--ce-accent-bg) 18%, transparent);
}

.search-box input {
  flex: 1;
  min-width: 0;
  height: 100%;
  border: none;
  outline: none;
  background: transparent;
  color: var(--ce-text-primary);
  font: var(--ce-type-body);
}

.search-box input::placeholder {
  color: var(--ce-text-tertiary);
}

.proxy-empty {
  margin-top: var(--ce-space-8);
}

.split {
  display: grid;
  grid-template-columns: 240px minmax(0, 1fr);
  gap: var(--ce-space-4);
  min-height: 0;
}

@media (max-width: 959px) {
  .split {
    grid-template-columns: minmax(0, 1fr);
  }
  .group-list {
    display: flex;
    overflow-x: auto;
    gap: var(--ce-space-2);
    padding-bottom: var(--ce-space-2);
  }
}

.group-list {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-1);
}

.group-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--ce-space-2);
  padding: var(--ce-space-2) var(--ce-space-3);
  border: none;
  border-radius: var(--ce-radius-sm);
  background: transparent;
  cursor: pointer;
  text-align: left;
  min-height: var(--ce-row-h);
  transition: background-color var(--ce-dur-fast) var(--ce-ease-standard);
}

.group-row:hover {
  background: var(--ce-fill-hover);
}

.group-row.is-active {
  background: var(--ce-accent-soft);
  color: var(--ce-accent-fg);
}

.group-name {
  flex: none;
  font: var(--ce-type-body-strong);
  color: inherit;
  white-space: nowrap;
}

.group-now {
  flex: 1;
  min-width: 0;
  text-align: right;
  font: var(--ce-type-callout);
  color: var(--ce-text-tertiary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  /* 不设 max-width：吃满组行剩余宽度，长节点名以省略号自适应收尾 */
}

.is-active .group-now {
  color: inherit;
}

.detail {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-3);
  min-width: 0;
}

.detail-head {
  display: flex;
  align-items: center;
  gap: var(--ce-space-3);
}

.detail-actions {
  display: flex;
  align-items: center;
  gap: var(--ce-space-2);
  margin-left: auto;
}

.detail-title {
  margin: 0;
  font: var(--ce-type-title-3);
  color: var(--ce-text-primary);
}

.detail-meta {
  font: var(--ce-type-callout);
  color: var(--ce-text-tertiary);
}

.note {
  margin: 0;
  font: var(--ce-type-callout);
  color: var(--ce-text-tertiary);
}

.region-pills {
  display: flex;
  align-items: center;
  gap: var(--ce-space-2);
  overflow-x: auto;
  padding: 2px 0;
}

.region-pill {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 4px 12px;
  border-radius: var(--ce-radius-full);
  border: 1px solid var(--ce-border);
  background: var(--ce-bg-surface);
  color: var(--ce-text-secondary);
  font: var(--ce-type-caption);
  cursor: pointer;
  white-space: nowrap;
  transition: all var(--ce-dur-fast) var(--ce-ease-standard);
}

.region-pill:hover {
  border-color: var(--ce-text-disabled);
  color: var(--ce-text-primary);
}

.region-pill.is-active {
  border-color: var(--ce-accent-bg);
  background: var(--ce-accent-soft);
  color: var(--ce-accent-fg);
  font-weight: 600;
}

.pill-flag {
  font-size: 13px;
  line-height: 1;
}

.tile-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 200px), 1fr));
  gap: var(--ce-space-3);
}

.icon-btn {
  width: var(--ce-control-h);
  padding: 0;
}
</style>
