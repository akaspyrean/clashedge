<!-- 设置 · TUN：虚拟网卡参数。 -->
<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { ChevronRight } from "@lucide/vue";
import type { ClashConfig } from "@/api/config";
import PrefList from "@/components/PrefList.vue";
import PrefRow from "@/components/PrefRow.vue";
import { useAction } from "@/composables/useAction";
import { useTunElevation } from "@/composables/useTunElevation";
import { useConfigStore } from "@/stores/config";

const { t } = useI18n();
const configStore = useConfigStore();
const cfg = computed(() => configStore.config as ClashConfig);
const tun = useAction();
const elevation = useTunElevation();

const interfaceName = computed({
  get: () => cfg.value.tun["interface-name"] ?? "",
  set: (v: string) => {
    cfg.value.tun["interface-name"] = v || null;
  },
});

const onTun = (v: boolean | string | number) => {
  const on = Boolean(v);
  return tun.run(() => configStore.setTunMode(on), {
    success: on ? t("dashboard.tun_enabled") : t("dashboard.tun_disabled"),
    onError: on ? elevation.handleError : undefined,
  });
};
</script>

<template>
  <PrefList>
    <PrefRow :title="t('tun.enable')" :hint="t('tun.enable_hint')">
      <template #default="{ label }">
        <input type="checkbox" role="switch" class="ce-switch" :checked="cfg.tun.enable" :aria-label="label" :disabled="tun.busy.value" @change="onTun(($event.target as HTMLInputElement).checked)" />
      </template>
    </PrefRow>
    <PrefRow :title="t('tun.stack')" wide>
      <template #default="{ label }">
        <select v-model="cfg.tun.stack" class="ce-select stack-select" :aria-label="label">
          <option value="mixed">{{ t("tun.stack_mixed") }}</option>
          <option value="system">{{ t("tun.stack_system") }}</option>
          <option value="gvisor">{{ t("tun.stack_gvisor") }}</option>
        </select>
      </template>
    </PrefRow>
    <PrefRow :title="t('tun.auto_route')" :hint="t('tun.auto_route_hint')">
      <template #default="{ label }">
        <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.tun['auto-route']" :aria-label="label" />
      </template>
    </PrefRow>
    <PrefRow :title="t('tun.strict_route')" :hint="t('tun.strict_route_hint')">
      <template #default="{ label }">
        <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.tun['strict-route']" :aria-label="label" />
      </template>
    </PrefRow>

    <details class="tun-advanced">
      <summary>
        <ChevronRight :size="16" :stroke-width="1.75" aria-hidden="true" />
        <span>{{ t("tun.advanced") }}</span>
      </summary>
      <PrefRow :title="t('tun.auto_detect_interface')" :hint="t('tun.auto_detect_interface_hint')">
        <template #default="{ label }">
          <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.tun['auto-detect-interface']" :aria-label="label" />
        </template>
      </PrefRow>
      <PrefRow :title="t('tun.interface_name')" :hint="t('tun.interface_name_hint')">
        <template #default="{ label }">
          <input
            v-model="interfaceName"
            class="ce-input control-input"
            :aria-label="label"
            :placeholder="t('tun.interface_name_placeholder')"
          />
        </template>
      </PrefRow>
      <PrefRow :title="t('tun.endpoint_independent_nat')" :hint="t('tun.endpoint_independent_nat_hint')">
        <template #default="{ label }">
          <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.tun['endpoint-independent-nat']" :aria-label="label" />
        </template>
      </PrefRow>
    </details>
  </PrefList>
</template>

<style scoped>
.stack-select {
  width: 100%;
  max-width: 360px;
}

.control-input {
  width: var(--settings-control-w, 208px);
}

.tun-advanced {
  border-top: 1px solid var(--ce-border);
}

.tun-advanced > summary {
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

.tun-advanced > summary::-webkit-details-marker {
  display: none;
}

.tun-advanced > summary:hover {
  color: var(--ce-text-primary);
}

.tun-advanced > summary:focus-visible {
  outline: 2px solid var(--ce-accent-fg);
  outline-offset: 2px;
  border-radius: var(--ce-radius-sm);
}

.tun-advanced > summary svg {
  flex: none;
  transition: transform var(--ce-dur-fast) var(--ce-ease-standard);
}

.tun-advanced[open] > summary svg {
  transform: rotate(90deg);
}
</style>
