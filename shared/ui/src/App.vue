<!-- src/App.vue - 应用外壳：自绘标题栏 + 侧边栏导航 + 内容区
     深色主题；界面文案随配置语言响应式切换。
     主窗口已设置 set_decorations(false)，故需自绘标题栏提供窗口控制。 -->
<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { useI18n } from "vue-i18n";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  House,
  Globe,
  Layers,
  ListFilter,
  Cable,
  ScrollText,
  SlidersHorizontal,
  Minus,
  Maximize,
  Copy,
  X,
} from "@lucide/vue";
import { toast } from "@/composables/useToast";
import { useAppStore } from "@/stores/app";
import { useConfigStore } from "@/stores/config";
import { useCoreStore } from "@/stores/core";
import { utilApi } from "@/api/util";
import DegradedBanner from "@/components/DegradedBanner.vue";
import StatusBanner from "@/components/StatusBanner.vue";
import CeConfirmDialog from "@/components/ui/CeConfirmDialog.vue";
import CeToast from "@/components/ui/CeToast.vue";
import { getTheme, setTheme } from "./theme";
import brandMark from "./assets/clashedge-brand.svg?raw";
import { resolveTridentState } from "@/utils/trident-status";

const appStore = useAppStore();
const configStore = useConfigStore();
const coreStore = useCoreStore();
const route = useRoute();
const { t } = useI18n();
const logoState = computed(() =>
  coreStore.statusAvailable
    ? resolveTridentState(
        coreStore.status?.status ?? "stopped",
        coreStore.status?.link ?? "unknown",
        configStore.proxyMode,
        {
          systemProxyRequired: configStore.systemProxy,
          systemProxyActive: coreStore.status?.system_proxy_active ?? false,
          tunRequired: configStore.tunEnabled,
          tunActive: coreStore.status?.tun_active ?? false,
        },
      )
    : "error",
);
const logoLabel = computed(() => {
  if (!coreStore.statusAvailable) return t("dashboard.status_unavailable");
  const status = coreStore.status?.status ?? "stopped";
  const state = logoState.value;
  const modeLabel = state === "error"
    ? t("common.error")
    : state === "stopped"
      ? status === "running"
        ? t("dashboard.status_idle")
        : t("dashboard.stopped")
      : t(`tray.mode_${state}`);
  const lifecycleLabel = status.startsWith("recovering:")
    ? t("dashboard.recovering")
    : status === "starting"
      ? t("dashboard.starting")
      : status === "stopping"
        ? t("dashboard.stopping")
        : "";
  const primaryLabel = lifecycleLabel
    ? state === "error"
      ? `${t("common.error")} · ${lifecycleLabel}`
      : lifecycleLabel
    : modeLabel;
  const stateLabel = (value: boolean | null | undefined) =>
    value === true ? t("common.enabled") : value === false ? t("common.disabled") : t("common.unknown");
  const systemProxyLabel = `${t("dashboard.system_proxy")}: ${stateLabel(coreStore.status?.system_proxy_active)}`;
  const tunLabel = `${t("dashboard.tun_mode")}: ${stateLabel(coreStore.status?.tun_active)}`;
  return [primaryLabel, systemProxyLabel, tunLabel].join(" · ");
});

onMounted(async () => {
  setTheme(getTheme());

  try {
    await configStore.load();
  } catch (e) {
    console.error("加载配置失败，使用默认值兜底", e);
  }
  try {
    await Promise.all([appStore.init(), coreStore.refresh()]);
  } catch (e) {
    console.error("应用/核心状态初始化失败，继续显示窗口", e);
  }

  // 等初始化完成后 show，避免黑色闪屏。isAutostart() IPC 失败时按「非自启动」处理，
  // 保证窗口照常显示（浏览器 dev 环境下 win.show 不可用，由外层 catch 忽略）。
  try {
    const autostart = await utilApi.isAutostart().catch(() => false);
    if (!autostart) {
      await win.show();
    }
  } catch (e) {
    console.error("显示主窗口失败（非 Tauri 环境可忽略）", e);
  }
  void syncMaximized();
  try {
    unlistenResized = await win.onResized(() => {
      void syncMaximized();
    });
  } catch {
    pollTimer = window.setInterval(() => {
      void syncMaximized();
    }, 500);
  }
  narrowMql.addEventListener("change", onNarrowChange);
});

onUnmounted(() => {
  unlistenResized?.();
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  narrowMql.removeEventListener("change", onNarrowChange);
});


// 避免「界面看似运行、实际代理端口已死」的假象。
const coreError = computed(() => {
  if (!coreStore.statusAvailable) return "";
  const s = coreStore.status?.status ?? "";
  return s.startsWith("error:") ? s.slice("error:".length).trim() : "";
});

const mainEl = ref<HTMLElement | null>(null);

function focusMain() {
  mainEl.value?.focus({ preventScroll: true });
}

watch(
  () => route.path,
  async () => {
    await nextTick();
    const key = menuItems.find((m) => route.path.startsWith(m.path))?.key;
    document.title = key ? `${t(key)} - ClashEdge` : "ClashEdge";
    mainEl.value?.scrollTo({ top: 0 });
    focusMain();
  },
);

watch(
  () => configStore.locale,
  (loc) => {
    document.documentElement.lang = loc ?? "zh-CN";
  },
  { immediate: true },
);

const menuItems = [
  { path: "/dashboard", key: "nav.dashboard", icon: House },
  { path: "/proxies", key: "nav.proxies", icon: Globe },
  { path: "/profiles", key: "nav.profiles", icon: Layers },
  { path: "/rules", key: "nav.rules", icon: ListFilter },
  { path: "/connections", key: "nav.connections", icon: Cable },
  { path: "/logs", key: "nav.logs", icon: ScrollText },
  { path: "/settings", key: "nav.settings", icon: SlidersHorizontal },
];

const win = getCurrentWindow();
const isMaximized = ref(false);
let unlistenResized: (() => void) | undefined;
let pollTimer: number | undefined;

async function syncMaximized() {
  try {
    isMaximized.value = await win.isMaximized();
  } catch {
  }
}

async function onMinimize() {
  try {
    await win.minimize();
  } catch {
  }
}

async function onToggleMaximize() {
  try {
    await win.toggleMaximize();
  } catch {
  }
}

let closeHintShown = false;

async function onClose() {
  // 首次点击提示用户应用仍在托盘运行，避免误以为已退出。
  if (!closeHintShown) {
    closeHintShown = true;
    toast.info(t("titlebar.minimized_to_tray"));
  }
  try {
    await win.close();
  } catch {
  }
}

const narrowMql = window.matchMedia("(max-width: 749px)");
const isNarrow = ref(narrowMql.matches);

function onNarrowChange(e: MediaQueryListEvent) {
  isNarrow.value = e.matches;
}
</script>

<template>

    <div class="frame">
      <button type="button" class="skip-link" @click="focusMain">{{ $t("a11y.skip_to_content") }}</button>
      <header class="titlebar">
        <div class="titlebar-drag" data-tauri-drag-region>
          <h1 class="titlebar-title" data-tauri-drag-region>
            <span
              class="brand-mark"
              :class="`brand-mark--${logoState}`"
              role="img"
              :aria-label="logoLabel"
              :title="logoLabel"
              v-html="brandMark"
            />
            <span>ClashEdge</span>
          </h1>
        </div>
        <div class="titlebar-controls">
          <button
            type="button"
            class="tb-btn"
            :title="$t('titlebar.minimize')"
            :aria-label="$t('titlebar.minimize')"
            @click="onMinimize"
          >
            <Minus :size="14" :stroke-width="1.75" />
          </button>
          <button
            type="button"
            class="tb-btn"
            :title="isMaximized ? $t('titlebar.restore') : $t('titlebar.maximize')"
            :aria-label="isMaximized ? $t('titlebar.restore') : $t('titlebar.maximize')"
            @click="onToggleMaximize"
          >
            <Maximize v-if="!isMaximized" :size="13" :stroke-width="1.75" />
            <Copy v-else :size="13" :stroke-width="1.75" />
          </button>
          <button
            type="button"
            class="tb-btn tb-close"
            :title="$t('titlebar.close')"
            :aria-label="$t('titlebar.close')"
            @click="onClose"
          >
            <X :size="14" :stroke-width="1.75" />
          </button>
        </div>
      </header>

      <div class="app-shell">
        <aside class="app-aside" :class="{ narrow: isNarrow }">
          <nav class="app-menu" :aria-label="$t('a11y.main_navigation')">
            <router-link
              v-for="item in menuItems"
              :key="item.path"
              :to="item.path"
              class="menu-item"
              :class="{ 'is-active': route.path === item.path }"
              :title="$t(item.key)"
            >
              <component :is="item.icon" :size="20" :stroke-width="1.75" />
              <span class="menu-label">{{ $t(item.key) }}</span>
            </router-link>
          </nav>
        </aside>
        <main id="main-content" ref="mainEl" class="app-main" tabindex="-1">
          <DegradedBanner />
          <StatusBanner v-if="coreError" :title="coreError" type="error" />
          <router-view v-slot="{ Component }">
            <transition name="view" mode="out-in">
              <component :is="Component" />
            </transition>
          </router-view>
        </main>
      </div>
    </div>
    <CeConfirmDialog />
    <CeToast />
</template>

<style scoped>
.frame {
  height: 100vh;
  box-sizing: border-box;
  padding-top: env(safe-area-inset-top);
  padding-bottom: env(safe-area-inset-bottom);
  padding-left: env(safe-area-inset-left);
  padding-right: env(safe-area-inset-right);
  display: flex;
  flex-direction: column;
  background-color: var(--ce-bg-page);
}

.titlebar {
  flex: none;
  height: 36px;
  display: flex;
  align-items: stretch;
  background-color: var(--ce-bg-surface);
  border-bottom: 1px solid var(--ce-border);
  user-select: none;
  flex-shrink: 0;
}

.titlebar-drag {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  padding: 0 20px;
  cursor: default;
}

.titlebar-title {
  margin: 0;
  font: var(--ce-type-caption);
  font-weight: 600;
  letter-spacing: 0.3px;
  color: var(--ce-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  display: flex;
  align-items: center;
  gap: var(--ce-space-2);
}

.brand-mark {
  display: inline-flex;
  width: 20px;
  height: 20px;
  flex: none;
}

.brand-mark :deep(svg) {
  width: 100%;
  height: 100%;
}

.brand-mark :deep(#proxy-status-trident) {
  transition: fill var(--ce-dur-base) var(--ce-ease-standard);
}

.brand-mark--stopped :deep(#proxy-status-trident) { fill: var(--ce-trident-status-stopped); }
.brand-mark--rule :deep(#proxy-status-trident) { fill: var(--ce-trident-status-rule); }
.brand-mark--global :deep(#proxy-status-trident) { fill: var(--ce-trident-status-global); }
.brand-mark--direct :deep(#proxy-status-trident) { fill: var(--ce-trident-status-direct); }
.brand-mark--error :deep(#proxy-status-trident) { fill: var(--ce-trident-status-error); }

.titlebar-controls {
  flex: none;
  display: flex;
  align-items: stretch;
}

.tb-btn {
  width: 46px;
  border: none;
  margin: 0;
  padding: 0;
  background: transparent;
  color: var(--ce-text-secondary);
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition:
    background-color var(--ce-dur-fast) var(--ce-ease-standard),
    color var(--ce-dur-fast) var(--ce-ease-standard);
}

.tb-btn:hover {
  background-color: var(--ce-fill-hover);
  color: var(--ce-text-primary);
}

.tb-close:hover {
  background-color: var(--ce-danger-fg);
  color: var(--ce-on-accent);
}

.tb-btn:focus-visible {
  outline: 2px solid var(--ce-accent-fg);
  outline-offset: -2px;
}

.app-aside {
  width: var(--ce-sidebar-w);
}

.app-aside.narrow {
  width: var(--ce-sidebar-w-collapsed);
}

.app-aside.narrow .menu-label {
  display: none;
}

.app-aside.narrow .app-menu .menu-item {
  justify-content: center;
  padding: 0 !important;
}

.app-shell {
  flex: 1;
  min-height: 0;
  height: auto;
}

.titlebar-title {
  margin: 0;
}

.skip-link {
  position: absolute;
  left: 8px;
  top: -48px;
  z-index: 3000;
  padding: 8px 14px;
  border-radius: var(--ce-radius-md);
  border: 1px solid var(--ce-accent-fg);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  font-size: 13px;
}

.skip-link:focus-visible {
  top: 8px;
}

.app-main:focus {
  outline: none;
}

@media (max-width: 749px) {
  .titlebar {
    display: none;
  }

  .app-shell {
    flex-direction: column;
  }

  .app-main {
    order: 1;
    padding: var(--ce-space-3);
    /* 底部标签栏 56px + 安全区，避免内容被遮挡。 */
    padding-bottom: calc(56px + var(--ce-space-4) + env(safe-area-inset-bottom));
  }

  .app-aside,
  .app-aside.narrow {
    order: 2;
    width: 100%;
    height: auto;
    flex-direction: row;
    border-right: none;
    border-top: 1px solid var(--ce-border);
    padding-bottom: env(safe-area-inset-bottom);
  }

  .app-aside .app-menu {
    flex-direction: row;
    overflow: visible;
  }

  .app-aside.narrow .app-menu .menu-item {
    flex: 1 1 0;
    flex-direction: column;
    justify-content: center;
    height: 56px;
    gap: 2px;
    margin: 0;
    padding: 6px 2px !important;
    border-radius: 0;
  }

  .app-aside.narrow .menu-label {
    display: inline;
    font: var(--ce-type-caption);
    line-height: 1;
  }

  .app-aside .app-menu .menu-item.is-active,
  .app-aside .app-menu .menu-item:not(.is-active):hover {
    background: transparent;
  }

  .app-aside .app-menu .menu-item.is-active {
    color: var(--ce-accent-fg);
  }
}
</style>
