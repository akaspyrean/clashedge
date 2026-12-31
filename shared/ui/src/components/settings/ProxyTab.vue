<!-- 设置 · 代理：代理行为与网络参数（模式 / 系统代理 / 端口 / 局域网 / 嗅探）。
     TUN 总开关与虚拟网卡参数在「TUN」分组，不在本组重复。 -->
<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { ChevronRight } from "@lucide/vue";
import type { ClashConfig } from "@/api/config";
import { securityApi, type SecurityStatus } from "@/api/security";
import { proxyApi } from "@/api/proxy";
import PrefList from "@/components/PrefList.vue";
import PrefRow from "@/components/PrefRow.vue";
import { useAction } from "@/composables/useAction";
import { useConfirm } from "@/composables/useConfirm";
import { useConfigStore } from "@/stores/config";
import { isValidCidr } from "@/utils/format";

const { t } = useI18n();
const configStore = useConfigStore();
const cfg = computed(() => configStore.config as ClashConfig);
const confirm = useConfirm();
const security = ref<SecurityStatus | null>(null);
const securitySnapshot = ref<string | null>(null);
let securityRequest = 0;
let alive = true;

const securityBaselineKey = () =>
  JSON.stringify([
    configStore.baseline?.["kill-switch"],
    configStore.baseline?.tun?.enable,
  ]);

async function loadSecurityStatus() {
  const request = ++securityRequest;
  const snapshot = securityBaselineKey();
  security.value = null;
  securitySnapshot.value = null;
  try {
    const status = await securityApi.getStatus();
    if (request === securityRequest && alive) {
      security.value = status;
      securitySnapshot.value = snapshot;
    }
  } catch {
    if (request === securityRequest && alive) security.value = null;
  }
}

onMounted(loadSecurityStatus);
onUnmounted(() => {
  alive = false;
  securityRequest += 1;
});
watch(
  () => [configStore.baseline?.["kill-switch"], configStore.baseline?.tun?.enable],
  () => {
    void loadSecurityStatus();
  },
);

const killSwitchMechanism = computed(() => {
  const mechanism = security.value?.killSwitch.mechanism ?? "";
  if (mechanism === "windows-wfp-persistent") return t("general.kill_switch_mechanism_windows");
  if (mechanism === "mobile-vpnservice") return t("general.kill_switch_mechanism_mobile");
  return mechanism;
});
const killSwitchStatus = computed(() => {
  const status = security.value?.killSwitch;
  if (!status) return "";
  if (status.state === "enforced") {
    return t("general.kill_switch_status_enforced", { mechanism: killSwitchMechanism.value });
  }
  if (status.state === "disabled") return t("general.kill_switch_status_disabled");
  if (cfg.value["kill-switch"] && !cfg.value.tun.enable) {
    return t("general.kill_switch_status_tun_required");
  }
  if (/Persistent Windows protection is not installed/i.test(status.reason ?? "")) {
    return t("general.kill_switch_status_admin_required");
  }
  return t("general.kill_switch_status_unavailable", { reason: status.reason ?? "" });
});
const killSwitchNeedsElevation = computed(
  () =>
    security.value?.killSwitch.state === "unavailable" &&
    securitySnapshot.value === securityBaselineKey() &&
    !!cfg.value["kill-switch"] &&
    cfg.value.tun.enable &&
    /administrator permission/i.test(security.value.killSwitch.reason ?? ""),
);

async function onKillSwitch(e: Event) {
  const input = e.target as HTMLInputElement;
  const enable = input.checked;
  if (!enable) {
    const ok = await confirm(t("general.kill_switch_disable_confirm"), { danger: true });
    if (!ok) {
      input.checked = Boolean(cfg.value["kill-switch"]);
      return;
    }
  }
  cfg.value["kill-switch"] = enable;
}

async function relaunchForProtection() {
  const request = securityRequest;
  const snapshot = securityBaselineKey();
  const ok = await confirm(t("general.kill_switch_elevation_confirm"));
  if (!ok || !alive) return;
  if (
    request !== securityRequest ||
    snapshot !== securityBaselineKey() ||
    !killSwitchNeedsElevation.value
  ) {
    return;
  }
  await protectionElevation.run(() => proxyApi.relaunchForProtection());
}

const mode = useAction();
const systemProxy = useAction();
const protectionElevation = useAction();

const proxyModes = ["rule", "global", "direct"];

const lanAllowedIpsText = computed({
  get: () => cfg.value["lan-allowed-ips"]?.join(", ") ?? "",
  set: (v: string) => {
    const list = v
      .split(/[\n,]/)
      .map((s) => s.trim())
      .filter(Boolean);
    cfg.value["lan-allowed-ips"] = list;
  },
});

const lanAllowedIpsWarning = computed(() => {
  const bad = (cfg.value["lan-allowed-ips"] ?? []).filter((e) => !isValidCidr(e));
  return bad.length ? t("general.lan_ips_invalid", { ips: bad.join(", ") }) : "";
});

const onMode = (v: string) => mode.run(() => configStore.setProxyMode(v), { success: true });
const onSystemProxy = (v: boolean | string | number) =>
  systemProxy.run(() => configStore.setSystemProxy(Boolean(v)), { success: true });

async function onAllowLan(val: boolean | string | number) {
  if (!val) {
    cfg.value["allow-lan"] = false;
    return;
  }
  if (await confirm(t("general.allow_lan_confirm"))) cfg.value["allow-lan"] = true;
}
</script>

<template>
  <PrefList>
    <PrefRow :title="t('general.proxy_mode')" :hint="t('general.proxy_mode_hint')">
      <template #default="{ label }">
        <select
          :value="cfg.mode"
          class="ce-select control-select"
          :aria-label="label"
          :disabled="mode.busy.value"
          @change="onMode(($event.target as HTMLSelectElement).value)"
        >
          <option v-for="m in proxyModes" :key="m" :value="m">{{ t("tray.mode_" + m) }}</option>
        </select>
      </template>
    </PrefRow>

    <PrefRow :title="t('general.system_proxy')" :hint="t('dashboard.system_proxy_hint')">
      <template #default="{ label }">
        <input type="checkbox" role="switch" class="ce-switch" :checked="cfg['system-proxy']" :aria-label="label" :disabled="systemProxy.busy.value" @change="onSystemProxy(($event.target as HTMLInputElement).checked)" />
      </template>
    </PrefRow>

    <PrefRow :title="t('general.kill_switch')" :hint="t('general.kill_switch_hint')">
      <template #info>
        <div
          v-if="killSwitchStatus"
          class="kill-switch-status"
          :data-state="security?.killSwitch.state"
          role="status"
        >
          {{ killSwitchStatus }}
          <button
            v-if="killSwitchNeedsElevation"
            type="button"
            class="kill-switch-elevation"
            @click="relaunchForProtection"
          >
            {{ t("general.kill_switch_elevation_action") }}
          </button>
        </div>
      </template>
      <template #default="{ label }">
        <input
          type="checkbox"
          role="switch"
          class="ce-switch"
          :checked="cfg['kill-switch']"
          :aria-label="label"
          @change="onKillSwitch"
        />
      </template>
    </PrefRow>

    <PrefRow :title="t('general.mixed_port')">
      <template #default="{ label }">
        <input
          class="ce-input port-input"
          :value="String(cfg['mixed-port'])"
          type="number"
          min="1"
          max="65535"
          :aria-label="label"
          @input="cfg['mixed-port'] = Number(($event.target as HTMLInputElement).value) || 1"
        />
      </template>
    </PrefRow>

    <PrefRow :title="t('general.allow_lan')">
      <template #default="{ label }">
        <input type="checkbox" role="switch" class="ce-switch" :checked="cfg['allow-lan']" :aria-label="label" @change="onAllowLan(($event.target as HTMLInputElement).checked)" />
      </template>
    </PrefRow>

    <details v-if="cfg['allow-lan']" class="lan-advanced">
      <summary>
        <ChevronRight :size="16" :stroke-width="1.75" aria-hidden="true" />
        <span>{{ t("general.lan_advanced") }}</span>
      </summary>
      <PrefRow :title="t('general.bind_address')" :hint="t('general.bind_address_hint')">
        <template #default="{ label }">
          <input
            id="lan-bind-address"
            v-model="cfg['bind-address']"
            class="ce-input control-input"
            :aria-label="label"
            :placeholder="t('general.bind_address_placeholder')"
          />
        </template>
      </PrefRow>
      <PrefRow :title="t('general.lan_allowed_ips')" :hint="t('general.lan_allowed_ips_hint')" wide>
        <template #info>
          <div v-if="lanAllowedIpsWarning" class="lan-ips-warning" role="alert">
            {{ lanAllowedIpsWarning }}
          </div>
        </template>
        <template #default="{ label }">
          <textarea
            id="lan-allowed-ips"
            v-model="lanAllowedIpsText"
            rows="2"
            class="ce-input lan-allowed-ips"
            :aria-label="label"
            :aria-invalid="lanAllowedIpsWarning ? 'true' : undefined"
            :placeholder="t('general.lan_allowed_ips_placeholder')"
          ></textarea>
        </template>
      </PrefRow>
    </details>

    <PrefRow :title="t('general.ipv6')">
      <template #default="{ label }"><input type="checkbox" role="switch" class="ce-switch" v-model="cfg.ipv6" :aria-label="label" /></template>
    </PrefRow>

    <PrefRow :title="t('general.sniffer')" :hint="t('general.sniffer_hint')">
      <template #default="{ label }"><input type="checkbox" role="switch" class="ce-switch" v-model="cfg.sniffer" :aria-label="label" /></template>
    </PrefRow>
  </PrefList>
</template>

<style scoped>
.control-select,
.control-input {
  width: var(--settings-control-w, 208px);
}

.port-input {
  width: 112px;
}

.lan-advanced {
  border-top: 1px solid var(--ce-border);
}

.lan-advanced > summary {
  display: flex;
  align-items: center;
  gap: var(--ce-space-1);
  min-height: var(--ce-row-h);
  padding: var(--ce-space-3) 0;
  list-style: none;
  font: var(--ce-type-callout);
  font-weight: 500;
  color: var(--ce-text-secondary);
  cursor: pointer;
}

.lan-advanced > summary::-webkit-details-marker {
  display: none;
}

.lan-advanced > summary:hover {
  color: var(--ce-text-primary);
}

.lan-advanced > summary:focus-visible {
  outline: 2px solid var(--ce-accent-fg);
  outline-offset: 2px;
  border-radius: var(--ce-radius-sm);
}

.lan-advanced > summary svg {
  flex: none;
  transition: transform var(--ce-dur-fast) var(--ce-ease-standard);
}

.lan-advanced[open] > summary svg {
  transform: rotate(90deg);
}

:deep(.lan-advanced + .pref-row) {
  border-top: 1px solid var(--ce-border);
}

.lan-allowed-ips {
  resize: vertical;
}

.lan-ips-warning {
  margin-top: var(--ce-space-1);
  font: var(--ce-type-caption);
  color: var(--ce-warning-fg);
}

.kill-switch-status {
  margin-top: var(--ce-space-1);
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
}

.kill-switch-status[data-state="enforced"] {
  color: var(--ce-success-fg);
}

.kill-switch-status[data-state="unavailable"] {
  color: var(--ce-warning-fg);
}

.kill-switch-elevation {
  margin-inline-start: var(--ce-space-2);
  border: 0;
  padding: 0;
  color: var(--ce-accent-fg);
  background: transparent;
  font: inherit;
  text-decoration: underline;
  cursor: pointer;
}
</style>
