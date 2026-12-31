<!-- src/views/SettingsView.vue - 设置：单页分组（常规 / 代理 / TUN / 高级 / 关于）+ 搜索
     本文件是外壳：加载配置、统一的「保存」、设置搜索（高亮命中并滚动到位）。
     每个分组的内容仍是独立组件（components/settings/*），各自管理状态与动作，
     所有设置项都在，只是由 5 个 Tab 改成了同一页的分组卡片；宽屏分两列。
     配置降级（config.yaml 损坏）的提示与确认在应用顶部横幅（DegradedBanner），不在本页。 --><script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { Search } from "@lucide/vue";
import AboutTab from "@/components/settings/AboutTab.vue";
import AdvancedTab from "@/components/settings/AdvancedTab.vue";
import GeneralTab from "@/components/settings/GeneralTab.vue";
import ProxyTab from "@/components/settings/ProxyTab.vue";
import TunTab from "@/components/settings/TunTab.vue";
import { useSettingsSave } from "@/composables/useSettingsSave";
import { useAppStore } from "@/stores/app";
import { useConfigStore } from "@/stores/config";

const appStore = useAppStore();
const configStore = useConfigStore();
const { saving, save } = useSettingsSave();

const pageEl = ref<HTMLElement | null>(null);
const retryConfigLoad = () => {
  void configStore.load().catch(() => {});
};

onMounted(async () => {
  if (!configStore.config) await configStore.load().catch(() => {});
  await appStore.loadAutostart();
});

const left = [
  { id: "general", title: "settings.tabs.general", comp: GeneralTab },
  { id: "proxy", title: "settings.tabs.proxy", comp: ProxyTab },
];
const right = [
  { id: "tun", title: "settings.tabs.tun", comp: TunTab },
  { id: "advanced", title: "settings.tabs.advanced", comp: AdvancedTab },
];

const query = ref("");
const hitCount = ref(0);
const searched = computed(() => query.value.trim().length > 0);
const openedBySearch = new Set<HTMLDetailsElement>();

async function applySearch(scroll = true) {
  await nextTick();
  const root = pageEl.value;
  if (!root) return;
  const q = query.value.trim().toLowerCase();
  const rows = Array.from(root.querySelectorAll<HTMLElement>(".pref-row"));
  const summaries = Array.from(root.querySelectorAll<HTMLElement>("details > summary"));
  let first: HTMLElement | null = null;
  let n = 0;
  if (q === "") {
    for (const details of openedBySearch) {
      if (details.isConnected) details.open = false;
    }
    openedBySearch.clear();
    for (const row of rows) row.classList.remove("pref-hit");
    for (const summary of summaries) summary.classList.remove("pref-hit");
    hitCount.value = 0;
    return;
  }
  for (const row of rows) {
    const hit = (row.textContent ?? "").toLowerCase().includes(q);
    row.classList.toggle("pref-hit", hit);
    if (hit) {
      const details = row.closest("details");
      if (details) {
        if (!details.open) openedBySearch.add(details);
        details.open = true;
      }
      n++;
      first ??= row;
    }
  }
  for (const summary of summaries) {
    const hit = (summary.textContent ?? "").toLowerCase().includes(q);
    summary.classList.toggle("pref-hit", hit);
    if (hit) {
      const details = summary.parentElement as HTMLDetailsElement | null;
      if (details && !details.open) {
        openedBySearch.add(details);
        details.open = true;
      }
      n++;
      first ??= summary;
    }
  }
  hitCount.value = n;
  if (scroll) first?.scrollIntoView?.({ block: "center", behavior: "smooth" });
}
watch(query, () => void applySearch(true));
watch(
  () => [configStore.locale, configStore.config?.["allow-lan"]],
  () => {
    if (query.value.trim()) void applySearch(false);
  },
  { flush: "post" },
);
</script>

<template>
  <div v-if="configStore.loadError" class="config-load-error" role="alert">
    <span>{{ $t("settings.config_load_failed") }}</span>
    <CeButton size="small" @click="retryConfigLoad">{{ $t("settings.config_retry") }}</CeButton>
  </div>
  <div v-if="configStore.config" ref="pageEl" class="page settings-page">
    <div class="toolbar">
      <label class="search-box">
        <Search :size="16" :stroke-width="1.75" aria-hidden="true" />
        <input
          v-model="query"
          type="search"
          :placeholder="$t('settings.search_placeholder')"
          :aria-label="$t('settings.search_placeholder')"
        />
      </label>
      <span v-if="searched" class="found" role="status">
        {{ hitCount > 0 ? $t("settings.search_count", { n: hitCount }) : $t("settings.search_none") }}
      </span>
      <CeButton class="save-btn" type="primary" :loading="saving" @click="save">{{ $t("common.save") }}</CeButton>
    </div>

    <div class="columns">
      <div class="column">
        <section v-for="g in left" :id="`settings-${g.id}`" :key="g.id" class="ce-card group" :aria-labelledby="`settings-${g.id}-title`">
          <h3 :id="`settings-${g.id}-title`" class="group-title">{{ $t(g.title) }}</h3>
          <component :is="g.comp" />
        </section>
      </div>
      <div class="column">
        <section v-for="g in right" :id="`settings-${g.id}`" :key="g.id" class="ce-card group" :aria-labelledby="`settings-${g.id}-title`">
          <h3 :id="`settings-${g.id}-title`" class="group-title">{{ $t(g.title) }}</h3>
          <component :is="g.comp" />
        </section>
      </div>
    </div>
    <section id="settings-about" class="ce-card group about-group" aria-labelledby="settings-about-title">
      <h3 id="settings-about-title" class="group-title">{{ $t("settings.tabs.about") }}</h3>
      <AboutTab />
    </section>
  </div>
</template>

<style scoped>
.config-load-error {
  display: flex;
  align-items: center;
  gap: var(--ce-space-3);
  margin-bottom: var(--ce-space-4);
  color: var(--ce-danger-fg);
}

.settings-page {
  --settings-control-w: 208px;
}

.toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--ce-space-3);
  margin-bottom: var(--ce-space-5);
}

.save-btn {
  margin-left: auto;
}

.found {
  color: var(--ce-text-tertiary);
  font: var(--ce-type-callout);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.search-box {
  display: flex;
  flex: 0 1 320px;
  align-items: center;
  gap: var(--ce-space-2);
  width: 320px;
  min-width: 0;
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
  border: 0;
  outline: none;
  background: transparent;
  color: var(--ce-text-primary);
  font: var(--ce-type-body);
}

.columns {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--ce-space-5);
  align-items: start;
  margin-bottom: var(--ce-space-5);
}

@media (max-width: 1199px) {
  .columns {
    grid-template-columns: minmax(0, 1fr);
  }
}

@media (max-width: 749px) {
  .settings-page {
    --settings-control-w: 160px;
  }

  .search-box {
    flex: 1 1 160px;
    width: auto;
  }
}

.column {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-5);
  min-width: 0;
}

.group-title {
  margin: 0 0 var(--ce-space-2);
  font: var(--ce-type-title-3);
  color: var(--ce-text-primary);
}

.settings-page :deep(summary.pref-hit) {
  border-radius: var(--ce-radius-sm);
  background: var(--ce-accent-soft);
}
</style>
