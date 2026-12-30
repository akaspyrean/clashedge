<!-- 设置 · 代理：代理行为与网络参数（模式 / 系统代理 / 端口 / 局域网 / 嗅探）。
     TUN 总开关与虚拟网卡参数在「TUN」分组，不在本组重复。 -->
<script setup lang="ts">
import { computed, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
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

async function loadSecurityStatus() {
  try {
    security.value = await securityApi.getStatus();
  } catch {
    security.value = null;
  }
}

onMounted(loadSecurityStatus);
watch(
  () => [configStore.baseline?.["kill-switch"], configStore.baseline?.tun?.enable],
  () => {
    void loadSecurityStatus();
  },
);

const killSwitchStatus = computed(() => {
  const status = security.value?.killSwitch;
  if (!status) return "";
  if (status.state === "enforced") {
    return t("general.kill_switch_status_enforced", { mechanism: status.mechanism });
  }
  if (status.state === "disabled") return t("general.kill_switch_status_disabled");
  if (/Persistent Windows protection is not installed/i.test(status.reason ?? "")) {
    return t("general.kill_switch_status_admin_required");
  }
  return t("general.kill_switch_status_unavailable", { reason: status.reason ?? "" });
});
const killSwitchNeedsElevation = computed(
  () =>
    security.value?.killSwitch.state === "unavailable" &&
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
  const ok = await confirm(t("general.kill_switch_elevation_confirm"));
  if (!ok) return;
  await protectionElevation.run(() => proxyApi.relaunchForProtection());
}

const mode = useAction();
const systemProxy = useAction();
const protectionElevation = useAction();

const proxyModes = ["rule", "global", "direct"];

const lanAdvancedOpen = ref(false);

const lanAllowedIpsText = computed({
  get: () => cfg.value["lan-allowed-ips"]?.join(", ") ?? "",
  set: (v: string) => {
    const list = v
      .split(/[\n,]/)
      .map((s) => s.trim())
      .filter(Boolean);
    cfg.value["lan-allowed-ips"] = list.length ? list : undefined;
  },
});

const lanAllowedIpsWarning = computed(() => {
  const bad = (cfg.value["lan-allowed-ips"] ?? []).filter((e) => !isValidCidr(e));
  return bad.length ? `${t("general.lan_ips_invalid")}: ${bad.join(", ")}` : "";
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
        class="ce-select"
        :aria-label="label"
        :disabled="mode.busy.value"
        style="width: 160px"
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
          class="ce-input"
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

    <!-- 高级限制：仅局域网连接开启时才显示 / 可设置 -->
    <details v-if="cfg['allow-lan']" class="lan-advanced" :open="lanAdvancedOpen" @toggle="lanAdvancedOpen = ($event.target as HTMLDetailsElement).open">
      <summary>{{ t("general.lan_advanced") }}</summary>
        <div class="sub-row">
          <label class="sub-label" for="lan-bind-address">{{ t("general.bind_address") }}</label>
          <input
            id="lan-bind-address"
            v-model="cfg['bind-address']"
            class="ce-input"
            :placeholder="t('general.bind_address_placeholder')"
          />
        </div>
        <div class="sub-row">
          <label class="sub-label" for="lan-allowed-ips">{{ t("general.lan_allowed_ips") }}</label>
          <textarea
            id="lan-allowed-ips"
            v-model="lanAllowedIpsText"
            rows="2"
            class="ce-input"
            :aria-invalid="lanAllowedIpsWarning ? 'true' : undefined"
            :placeholder="t('general.lan_allowed_ips_placeholder')"
          ></textarea>
          <span v-if="lanAllowedIpsWarning" class="lan-ips-warning" role="alert">
            {{ lanAllowedIpsWarning }}
          </span>
        </div>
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
.lan-advanced {
  margin: 0 0 var(--ce-space-1);
  border-top: none;
  border-bottom: none;
  background: var(--ce-fill-soft);
  border-radius: var(--ce-radius-md);
}

.sub-row {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-2);
  padding: var(--ce-space-2) 0;
}

.sub-label {
  font: var(--ce-type-callout);
  font-weight: 500;
  color: var(--ce-text-secondary);
}

.lan-ips-warning {
  font: var(--ce-type-caption);
  color: var(--ce-warning-fg);
}

.kill-switch-status {
  margin-top: var(--ce-space-1);
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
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
