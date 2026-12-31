<!-- 设置 · 高级：低频技术项集中在此（日志 / 地理数据 / 进程查找 / URL 覆写）。 -->
<script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import { computed, onMounted, onUnmounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ClashConfig } from "@/api/config";
import PrefList from "@/components/PrefList.vue";
import PrefRow from "@/components/PrefRow.vue";
import { useNotify } from "@/composables/useNotify";
import { useConfirm } from "@/composables/useConfirm";
import { backupApi } from "@/api/backup";
import { useConfigStore } from "@/stores/config";
import { useCoreStore } from "@/stores/core";
import { useGeodataStore } from "@/stores/geodata";
import { useProfilesStore } from "@/stores/profiles";
import { formatBytes } from "@/utils/format";

const { t } = useI18n();
const configStore = useConfigStore();
const geoStore = useGeodataStore();
const profilesStore = useProfilesStore();
const notify = useNotify();

const cfg = computed(() => configStore.config as ClashConfig);
const coreStore = useCoreStore();

const perAppModes = ["off", "allow", "disallow"];
const perAppPackages = computed({
  get: () => (cfg.value["per-app"]?.packages ?? []).join("\n"),
  set: (value: string) => {
    cfg.value["per-app"] = {
      ...cfg.value["per-app"],
      packages: value
        .split(/[\n,]/)
        .map((item) => item.trim())
        .filter(Boolean),
    };
  },
});

const logLevels = ["debug", "info", "warning", "error"];
// + mihomo 语义值（metax/v2ray）。默认值是 manual，选项必须包含它，
const geodataModes = ["manual", "use-external", "remote", "metax", "v2ray"];
const findProcessModes = ["off", "strict", "always"];

const geoSize = (f?: { exists: boolean; size: number }) => (f?.exists ? formatBytes(f.size) : "—");

async function onUpdateGeo() {
  try {
    await geoStore.update();
    notify.ok(t("geodata.done"));
  } catch (e) {
    notify.fail(e);
  }
}

const backupBusy = ref(false);
const confirm = useConfirm();

async function onExportBackup() {
  backupBusy.value = true;
  try {
    const path = await backupApi.export();
    notify.ok(t("backup.exported", { path }));
  } catch (e) {
    notify.fail(e);
  } finally {
    backupBusy.value = false;
  }
}

async function onRestoreBackup() {
  try {
    const json = await backupApi.pick();
    if (!json) return;
    const ok = await confirm(t("backup.confirm"), {
      danger: true,
      confirmText: t("backup.restore"),
    });
    if (!ok) return;
    backupBusy.value = true;
    await backupApi.import(json);
    notify.ok(t("backup.restored"));
  } catch (e) {
    notify.fail(e);
  } finally {
    backupBusy.value = false;
  }
}

let unlisten: UnlistenFn | undefined;
onMounted(async () => {
  void geoStore.refresh();
  unlisten = await listen("geodata-updated", () => void geoStore.refresh());
  try {
    await profilesStore.list();
  } catch (e) {
    notify.fail(e);
  }
});
onUnmounted(() => unlisten?.());
</script>

<template>
  <PrefList>
    <PrefRow :title="t('general.log_level')">
      <template #default="{ label }">
        <select v-model="cfg['log-level']" class="ce-select control-select" :aria-label="label">
          <option v-for="lv in logLevels" :key="lv" :value="lv">{{ t("general.log_" + lv) }}</option>
        </select>
      </template>
    </PrefRow>
    <PrefRow :title="t('general.find_process_mode')">
      <template #default="{ label }">
        <select v-model="cfg['find-process-mode']" class="ce-select control-select" :aria-label="label">
          <option v-for="m in findProcessModes" :key="m" :value="m">{{ t("general.fpm_" + m) }}</option>
        </select>
      </template>
    </PrefRow>
    <PrefRow :title="t('general.geodata_mode')">
      <template #default="{ label }">
        <select v-model="cfg['geodata-mode']" class="ce-select control-select" :aria-label="label">
          <option v-for="m in geodataModes" :key="m" :value="m">{{ t("general.gdm_" + m) }}</option>
        </select>
      </template>
    </PrefRow>
    <PrefRow :title="t('advanced.geoip_url')" :hint="t('advanced.geo_url_hint')" wide>
      <template #default="{ label }">
        <input v-model="cfg.advanced['geoip-url']" class="ce-input" :aria-label="label" />
      </template>
    </PrefRow>
    <PrefRow :title="t('advanced.geosite_url')" :hint="t('advanced.geo_url_hint')" wide>
      <template #default="{ label }">
        <input v-model="cfg.advanced['geosite-url']" class="ce-input" :aria-label="label" />
      </template>
    </PrefRow>
    <PrefRow :title="t('geodata.title')" wide>
      <template #info>
        <span v-if="geoStore.status" class="geo-status" role="status">
          GeoIP {{ geoSize(geoStore.status.geoip) }} · GeoSite {{ geoSize(geoStore.status.geosite) }}
        </span>
      </template>
      <div class="geo-row">
        <label class="geo-auto">
          <input type="checkbox" role="switch" class="ce-switch" v-model="cfg['geo-auto-update']" :aria-label="t('general.geo_auto_update')" />
          <span>{{ t("geodata.auto_switch") }}</span>
        </label>
        <CeButton :loading="geoStore.updating" @click="onUpdateGeo">
          {{ t("geodata.update_btn") }}
        </CeButton>
      </div>
    </PrefRow>
    <PrefRow :title="t('advanced.tcp_concurrent')" :hint="t('advanced.tcp_concurrent_hint')">
      <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.advanced['tcp-concurrent']" :aria-label="t('advanced.tcp_concurrent')" />
    </PrefRow>
    <PrefRow :title="t('advanced.unified_delay')" :hint="t('advanced.unified_delay_hint')">
      <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.advanced['unified-delay']" :aria-label="t('advanced.unified_delay')" />
    </PrefRow>
    <PrefRow
      v-if="coreStore.status?.vpn_supported"
      :title="t('per_app.title')"
      :hint="t('per_app.hint')"
      wide
    >
      <div class="per-app-row">
        <select
          v-model="cfg['per-app'].mode"
          class="ce-select control-select"
          :aria-label="t('per_app.mode')"
        >
          <option v-for="m in perAppModes" :key="m" :value="m">{{ t("per_app.mode_" + m) }}</option>
        </select>
        <textarea
          v-model="perAppPackages"
          class="ce-input per-app-packages"
          :disabled="cfg['per-app'].mode === 'off'"
          :placeholder="t('per_app.placeholder')"
          :aria-label="t('per_app.packages')"
          rows="3"
        />
      </div>
    </PrefRow>
    <PrefRow :title="t('backup.title')" :hint="t('backup.hint')" wide>
      <div class="backup-row">
        <CeButton :loading="backupBusy" @click="onExportBackup">{{ t("backup.export") }}</CeButton>
        <CeButton :loading="backupBusy" @click="onRestoreBackup">{{ t("backup.restore") }}</CeButton>
      </div>
    </PrefRow>
  </PrefList>
</template>

<style scoped>
.control-select {
  width: var(--settings-control-w, 208px);
}

.geo-row {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--ce-space-3);
  flex-wrap: wrap;
}

.geo-auto {
  display: inline-flex;
  align-items: center;
  gap: var(--ce-space-2);
  font: var(--ce-type-callout);
  color: var(--ce-text-secondary);
  cursor: pointer;
}

.geo-status {
  display: block;
  margin-top: var(--ce-space-1);
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
  font-variant-numeric: tabular-nums;
}

.backup-row {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--ce-space-2);
  flex-wrap: wrap;
}

.per-app-row {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: var(--ce-space-2);
  width: min(100%, 420px);
  margin-left: auto;
}

.per-app-packages {
  width: 100%;
  resize: vertical;
  font-family: var(--ce-font-mono);
}
</style>