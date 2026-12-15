<!-- src/views/DashboardView.vue - 首页：状态核心 + 实时流量
     设计约束：首页是「入口」，只做启停与状态；所有动作复用现有 store action。
     - 状态核心：启动/停止（主连接按钮）、重启、重载；代理模式/系统代理/TUN 三个快速开关
     - 实时流量：速率由 connections store 的累计值求差得出（沿用轮询策略，不另起轮询） -->
<script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import CeSegmented from "@/components/ui/CeSegmented.vue";
import CeSparkline from "@/components/ui/CeSparkline.vue";
import CeStatusCore, { type CoreState } from "@/components/ui/CeStatusCore.vue";
import { useAction } from "@/composables/useAction";
import { usePolling } from "@/composables/usePolling";
import { useTunElevation } from "@/composables/useTunElevation";
import { useConfigStore } from "@/stores/config";
import { pollIntervalFor, useConnectionsStore } from "@/stores/connections";
import { useCoreStore } from "@/stores/core";
import { useUpdateStatusStore } from "@/stores/updateStatus";
import { formatBytes, splitRate } from "@/utils/format";

const { t } = useI18n();
const core = useCoreStore();
const config = useConfigStore();
const connections = useConnectionsStore();
const updateStatus = useUpdateStatusStore();

// 流量轮询：沿用 connections store 的自适应间隔；核心未运行时不请求。
usePolling(
  async () => {
    if (core.status.running) await connections.refresh();
  },
  () => pollIntervalFor(connections.count),
);

// 自动更新状态：随轮询刷新（60s 一次；usePolling 会在挂载时立即拉一次）。
usePolling(
  async () => {
    await updateStatus.refresh();
  },
  () => 60_000,
);

/** 相对时间（unix 秒 → "3 小时前"）。0 / 非法值 → 空串。 */
function agoText(unixSecs: number): string {
  if (!unixSecs || unixSecs <= 0) return "";
  const secs = Math.max(0, Math.floor(Date.now() / 1000 - unixSecs));
  if (secs < 60) return t("dashboard.autoupdate_ago_now");
  if (secs < 3600) return t("dashboard.autoupdate_ago_min", { n: Math.floor(secs / 60) });
  if (secs < 86400) return t("dashboard.autoupdate_ago_hour", { n: Math.floor(secs / 3600) });
  return t("dashboard.autoupdate_ago_day", { n: Math.floor(secs / 86400) });
}

/** 单条更新记录 → 展示文本。 */
function recordLine(
  rec: { attempt: number; success: number; ok: boolean; error: string } | undefined,
  enabled: boolean,
): string {
  if (!enabled) return t("dashboard.autoupdate_disabled");
  if (!rec || rec.attempt <= 0) return t("dashboard.autoupdate_never_run");
  const when = agoText(rec.ok ? rec.attempt : rec.success || rec.attempt);
  const result = rec.ok
    ? t("dashboard.autoupdate_ok")
    : t("dashboard.autoupdate_failed");
  if (!rec.ok && rec.success > 0) {
    return t("dashboard.autoupdate_at", {
      when,
      result: `${result} · ${t("dashboard.autoupdate_last_ok", { when: agoText(rec.success) })}`,
    });
  }
  return t("dashboard.autoupdate_at", { when, result });
}

const geoUpdateLine = computed(() => {
  const s = updateStatus.status;
  if (!s) return "";
  return recordLine(s.geo, s.geo_enabled);
});

/** 订阅自动刷新：取"最近一次尝试"的那条作为总体状态。 */
const subscriptionUpdateLine = computed(() => {
  const s = updateStatus.status;
  if (!s) return "";
  const recs = Object.values(s.subscriptions ?? {});
  if (!recs.length) return s.subscription_enabled ? t("dashboard.autoupdate_never_run") : t("dashboard.autoupdate_disabled");
  const latest = recs.reduce((a, b) => (b.attempt > a.attempt ? b : a));
  return recordLine(latest, s.subscription_enabled);
});

/** 失败态（用于把文字染成 danger 色 + 悬停显示原因）。 */
const geoUpdateFailed = computed(() => {
  const s = updateStatus.status;
  return !!s?.geo_enabled && !!s?.geo?.attempt && !s.geo.ok;
});
const geoUpdateError = computed(() => updateStatus.status?.geo?.error ?? "");

const subUpdateFailed = computed(() => {
  const s = updateStatus.status;
  if (!s?.subscription_enabled) return false;
  const recs = Object.values(s.subscriptions ?? {});
  if (!recs.length) return false;
  const latest = recs.reduce((a, b) => (b.attempt > a.attempt ? b : a));
  return !!latest.attempt && !latest.ok;
});
const subUpdateError = computed(() => {
  const s = updateStatus.status;
  const recs = Object.values(s?.subscriptions ?? {});
  if (!recs.length) return "";
  const latest = recs.reduce((a, b) => (b.attempt > a.attempt ? b : a));
  return latest.error ?? "";
});

const running = computed(() => core.status.running);

// ---- 状态核心 ----
const coreError = computed(() => (core.status.status ?? "").startsWith("error:"));
/** Android/iOS 由 VPN 通道承载流量；桌面端是系统代理 / TUN。 */
const vpnSupported = computed(() => core.status.vpn_supported === true);
const vpnRunning = computed(() => core.status.vpn_running === true);
const carrying = computed(() => config.systemProxy || config.tunEnabled || vpnRunning.value);
const coreState = computed<CoreState>(() => {
  if (core.starting) return "starting";
  if (coreError.value) return "error";
  // 后台自愈/重启也会进入 starting；running=false 时不能误显示为已停止。
  const status = core.status.status ?? "";
  if (status === "starting" || status.startsWith("recovering")) return "starting";
  return running.value ? "running" : "stopped";
});
/** 核心错误详情（从状态字符串中提取） */
const coreErrorMessage = computed(() => {
  if (!coreError.value) return undefined;
  const status = core.status.status ?? "";
  const prefix = "error: ";
  const idx = status.indexOf(prefix);
  return idx >= 0 ? status.slice(idx + prefix.length) : undefined;
});
/** 后端巡检发现节点池整体失活 / 当前选路全部失效（已有自愈在跟进）。 */
const linkDegraded = computed(() => core.status.link === "degraded");
/** 「已连接」= 核心运行且系统代理或 TUN 至少开启一个；运行但没接管流量时如实说明。 */
const coreLabel = computed(() => {
  if (coreState.value !== "running") return undefined;
  if (linkDegraded.value) return t("dashboard.status_link_degraded");
  return carrying.value ? undefined : t("dashboard.status_idle");
});
const mixedPort = computed(() => config.config?.["mixed-port"] ?? "—");

// 动作守卫：restart/reload 无自带 starting 状态，用统一 busy 防连点；start/stop 由 store 兜底。
const coreActionBusy = ref(false);
const coreAction = useAction(coreActionBusy);
const startStop = useAction();
const onToggleCore = () =>
  startStop.run(() => (running.value && !coreError.value ? core.stop() : core.start()));
const onRestart = () => coreAction.run(() => core.restart());
const onReload = () => coreAction.run(() => core.reload());

const systemProxy = useAction();
const tun = useAction();
/** 代理模式分段：与代理页工具栏同一个 setProxyMode 动作，可就地快速切换。 */
const modeAction = useAction();
const modeOptions = computed(() =>
  ["rule", "global", "direct"].map((m) => ({ value: m, label: t(`tray.mode_${m}`) })),
);
const onModeChange = (mode: string) => modeAction.run(() => config.setProxyMode(mode));
/** 系统代理开关：走统一编排层（持久化意图 + 写注册表 + 托盘图标变色）。 */
const onSystemProxyChange = (val: boolean | string | number) =>
  systemProxy.run(() => config.setSystemProxy(Boolean(val)));
/** TUN 开关：与设置 › TUN 同一个 action；非管理员开启走 UAC 提权重启（确认后自动开启）。 */
const tunElevation = useTunElevation();
const onTunChange = (val: boolean | string | number) => {
  const on = Boolean(val);
  return tun.run(() => config.setTunMode(on), {
    success: on ? t("dashboard.tun_enabled") : t("dashboard.tun_disabled"),
    onError: on ? tunElevation.handleError : undefined,
  });
};

// ---- 实时流量 ----
const downRate = computed(() => splitRate(connections.rateDown[connections.rateDown.length - 1] ?? 0));
const upRate = computed(() => splitRate(connections.rateUp[connections.rateUp.length - 1] ?? 0));
const sessionLine = computed(() =>
  t("dashboard.session", {
    down: formatBytes(connections.downloadTotal),
    up: formatBytes(connections.uploadTotal),
    count: connections.count,
  }),
);
</script>

<template>
  <div class="page">
    <div class="dash-grid">
      <!-- 状态核心 -->
      <section class="ce-card core-card" :aria-label="$t('dashboard.core_status')">
        <CeStatusCore :state="coreState" :label="coreLabel" :error-message="coreErrorMessage" @toggle="onToggleCore">
          <template #info>
            <div class="core-info">
              <div class="core-info-line">
                <span class="core-info-key">{{ $t("dashboard.mixed_port") }}</span>
                <span class="core-info-value">{{ mixedPort }}</span>
              </div>
            </div>
          </template>
          <template #actions="{ statusText }">
            <div class="ce-core__actions">
              <span
                class="core-status-label"
                :class="{ 'is-idle': running && !carrying && !linkDegraded, 'is-warn': linkDegraded, 'is-error': coreError }"
                role="status"
              >{{ statusText }}</span>

              <CeButton size="small" :disabled="!running || coreActionBusy" @click="onRestart">{{ $t("dashboard.restart") }}</CeButton>
              <CeButton size="small" plain :disabled="!running || coreActionBusy" @click="onReload">{{ $t("dashboard.reload") }}</CeButton>
            </div>
          </template>
        </CeStatusCore>

        <div class="core-divider" aria-hidden="true"></div>

        <div class="core-controls">
          <div class="set-row">
            <span class="set-label">{{ $t("dashboard.proxy_mode") }}</span>
            <CeSegmented
              :model-value="config.proxyMode"
              :options="modeOptions"
              :ariaLabel="$t('dashboard.proxy_mode')"
              @update:model-value="(v) => onModeChange(String(v))"
            />
          </div>
          <div v-if="!vpnSupported" class="set-row">
            <span class="set-label">{{ $t("dashboard.system_proxy") }}</span>
            <input type="checkbox" role="switch" class="ce-switch" :checked="config.systemProxy" :aria-label="$t('dashboard.system_proxy')" :disabled="systemProxy.busy.value" @change="onSystemProxyChange(($event.target as HTMLInputElement).checked)" />
          </div>
          <div v-if="!vpnSupported" class="set-row">
            <span class="set-label">{{ $t("dashboard.tun_mode") }}</span>
            <input type="checkbox" role="switch" class="ce-switch" :checked="config.tunEnabled" :aria-label="$t('dashboard.tun_mode')" :disabled="tun.busy.value" @change="onTunChange(($event.target as HTMLInputElement).checked)" />
          </div>
          <p v-if="vpnSupported" class="vpn-hint">{{ $t("dashboard.vpn_managed") }}</p>
        </div>

        <!-- 自动更新状态 -->
        <dl class="autoupdate-list">
          <div class="autoupdate-row">
            <dt class="autoupdate-key">{{ $t("dashboard.autoupdate_node") }}</dt>
            <dd class="autoupdate-value" :class="{ 'is-failed': subUpdateFailed }" :title="subUpdateError">
              {{ subscriptionUpdateLine }}
            </dd>
          </div>
          <div class="autoupdate-row">
            <dt class="autoupdate-key">{{ $t("dashboard.autoupdate_geo") }}</dt>
            <dd class="autoupdate-value" :class="{ 'is-failed': geoUpdateFailed }" :title="geoUpdateError">
              {{ geoUpdateLine }}
            </dd>
          </div>
        </dl>
      </section>

      <!-- 实时流量 -->
      <section class="ce-card traffic-card" :aria-label="$t('dashboard.traffic_title')">
        <div class="traffic-top">
          <div class="rates">
            <div class="rate">
              <span class="rate-label is-down">↓ {{ $t("ui.chart.down") }}</span>
              <span class="rate-value">{{ downRate[0] }}</span>
              <span class="rate-unit">{{ downRate[1] }}</span>
            </div>
            <div class="rate">
              <span class="rate-label is-up">↑ {{ $t("ui.chart.up") }}</span>
              <span class="rate-value">{{ upRate[0] }}</span>
              <span class="rate-unit">{{ upRate[1] }}</span>
            </div>
          </div>
          <p class="session-line">{{ sessionLine }}</p>
        </div>
        <CeSparkline
          class="traffic-spark"
          :down="connections.rateDown"
          :up="connections.rateUp"
          :label="$t('dashboard.traffic_chart_label')"
        />
      </section>
    </div>
  </div>
</template>

<style scoped>
/* 两列 2:1 栅格；窗口宽度 < 960 时单列。 */
.dash-grid {
  display: grid;
  grid-template-columns: minmax(0, 2fr) minmax(0, 1fr);
  gap: var(--ce-space-4);
}

/* 实时流量卡片：右列。 */
.traffic-card {
  min-width: 0;
}

.autoupdate-list {
  margin: 0;
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-2);
  padding-top: var(--ce-space-3);
  border-top: 1px solid var(--ce-divider);
}

.autoupdate-row {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--ce-space-2) var(--ce-space-4);
  min-width: 0;
}

.autoupdate-key {
  margin: 0;
  font: var(--ce-type-body-strong);
  color: var(--ce-text-primary);
  white-space: nowrap;
}

.autoupdate-value {
  margin: 0;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font: var(--ce-type-callout);
  color: var(--ce-text-secondary);
}

.autoupdate-value.is-failed {
  color: var(--ce-danger-fg);
}

@media (max-width: 959px) {
  .dash-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}

/* ---- 状态核心 ---- */
.core-card {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-4);
}

.core-info {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-1);
}

.core-info-line {
  display: flex;
  align-items: baseline;
  gap: var(--ce-space-2);
  line-height: 1.4;
}

.core-info-key {
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
}

.core-info-value {
  font: var(--ce-type-title-3);
  color: var(--ce-text-primary);
  font-variant-numeric: tabular-nums;
}

/* 状态胶囊：颜色跟随核心状态（running / idle / error），文字保持可读。 */
.core-status-label {
  display: inline-flex;
  align-items: center;
  gap: var(--ce-space-2);
  padding: 2px var(--ce-space-2);
  border-radius: var(--ce-radius-full);
  background: var(--ce-fill-soft);
  font: var(--ce-type-caption);
  color: var(--ce-text-secondary);
  white-space: nowrap;
}

.core-status-label::before {
  content: "";
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--ce-idle);
}

.core-card :deep(.ce-core[data-state="running"]) .core-status-label:not(.is-idle) {
  background: var(--ce-success-soft);
  color: var(--ce-success-fg);
}

.core-card :deep(.ce-core[data-state="running"]) .core-status-label:not(.is-idle)::before {
  background: var(--ce-success-solid);
}

.core-status-label.is-idle,
.core-status-label.is-warn {
  background: var(--ce-warning-soft);
  color: var(--ce-warning-fg);
}

.core-status-label.is-idle::before,
.core-status-label.is-warn::before {
  background: var(--ce-warning-solid);
}

.core-status-label.is-error {
  background: var(--ce-danger-soft);
  color: var(--ce-danger-fg);
}

.core-status-label.is-error::before {
  background: var(--ce-danger-solid);
}

.core-divider {
  height: 1px;
  background: var(--ce-divider);
}

/* 底部三控件栅格：模式分段占首列（较宽），系统代理/TUN 次之；窄屏自动换行。 */
.core-controls {
  display: grid;
  flex-basis: 100%;
  grid-template-columns: minmax(0, 2fr) minmax(0, 1fr) minmax(0, 1fr);
  gap: var(--ce-space-4) var(--ce-space-5);
  align-items: center;
}

@media (max-width: 749px) {
  .core-controls {
    grid-template-columns: minmax(0, 1fr);
  }
}

.set-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--ce-space-3);
  min-width: 0;
}

/* 移动端：系统代理/TUN 不适用，说明 VPN 由主开关管理。 */
.vpn-hint {
  grid-column: 1 / -1;
  margin: 0;
  font: var(--ce-type-caption);
  color: var(--ce-text-secondary);
}

/* 代理模式只读展示当前模式（切换入口在代理页工具栏）。 */
.mode-value {
  font: var(--ce-type-body-strong);
  color: var(--ce-accent-fg);
}

.set-label {
  font: var(--ce-type-body-strong);
  color: var(--ce-text-primary);
}

/* ---- 实时流量 ---- */
.traffic-card {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-4);
  min-width: 0;
}

/* 顶部一行：左侧实时速率，右侧本次会话汇总（与图表 X 轴同宽对齐）。 */
.traffic-top {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--ce-space-2) var(--ce-space-4);
  min-width: 0;
}

.rates {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: var(--ce-space-2) var(--ce-space-6);
}

.rate {
  display: flex;
  align-items: baseline;
  gap: var(--ce-space-1);
}

.rate-label {
  font: var(--ce-type-caption);
}

.rate-label.is-down {
  color: var(--ce-chart-down);
}

.rate-label.is-up {
  color: var(--ce-chart-up);
}

.rate-value {
  font: var(--ce-type-body-strong);
  color: var(--ce-text-primary);
  font-variant-numeric: tabular-nums;
}

.rate-unit {
  font: var(--ce-type-caption);
  color: var(--ce-text-secondary);
}

/* 首页紧凑趋势图：右下角，与参考图一致；详细坐标轴在连接页。 */
.traffic-spark {
  margin-top: auto;
  margin-left: auto;
  width: min(100%, 380px);
}

.traffic-card :deep(.ce-spark) {
  height: 80px;
}

.session-line {
  margin: 0;
  margin-left: auto;
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
