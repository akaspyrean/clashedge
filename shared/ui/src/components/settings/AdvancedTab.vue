<!-- 设置 · 高级：低频技术项集中在此（日志 / 地理数据 / 进程查找 / URL 覆写）。 -->
<script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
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
const backupSelection = ref("");
const backupProfiles = computed(() =>
  profilesStore.profiles.filter((profile) => !profile.active),
);
const failoverHint = computed(() => {
  const active = profilesStore.failover?.active;
  return active
    ? t("profile_failover.active", { backup: active.backup_profile })
    : t("profile_failover.hint");
});
watch(
  () => profilesStore.failover?.backup_profile,
  (name) => (backupSelection.value = name ?? ""),
  { immediate: true },
);

const cfg = computed(() => configStore.config as ClashConfig);
const coreStore = useCoreStore();

// Android-only per-app VPN routing. The backend normalizes invalid package
// ids away; this control only edits the shared config.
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
// geodata-mode 合法值 = 应用级（manual/use-external/remote，不写给 mihomo）
// + mihomo 语义值（metax/v2ray）。默认值是 manual，选项必须包含它，
// 否则 select 找不到匹配项显示空白（界面状态 ≠ 应用状态）。
const geodataModes = ["manual", "use-external", "remote", "metax", "v2ray"];
// mihomo 官方模板：find-process-mode 只有 always / strict / off 三值。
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

async function onBackupChange(value: string) {
  try {
    await profilesStore.setBackupProfile(value || null);
    notify.ok(t("profile_failover.saved"));
  } catch (e) {
    backupSelection.value = profilesStore.failover?.backup_profile ?? "";
    notify.fail(e);
  }
}

// Full backup: subscriptions + settings + enabled set, not just the runtime config.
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

// 托盘触发 geo 更新时，本页的文件大小要跟随刷新。
let unlisten: UnlistenFn | undefined;
onMounted(async () => {
  void geoStore.refresh();
  unlisten = await listen("geodata-updated", () => void geoStore.refresh());
  try {
    await Promise.all([profilesStore.list(), profilesStore.loadFailover()]);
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
        <select v-model="cfg['log-level']" class="ce-select" :aria-label="label" style="width: 160px"><option v-for="lv in logLevels" :key="lv" :value="lv">{{ lv }}</option></select>
      </template>
    </PrefRow>
    <PrefRow :title="t('general.find_process_mode')">
      <template #default="{ label }">
        <select v-model="cfg['find-process-mode']" class="ce-select" :aria-label="label" style="width: 160px"><option v-for="m in findProcessModes" :key="m" :value="m">{{ t("general.fpm_" + m) }}</option></select>
      </template>
    </PrefRow>
    <PrefRow :title="t('general.geodata_mode')">
      <template #default="{ label }">
        <select v-model="cfg['geodata-mode']" class="ce-select" :aria-label="label" style="width: 160px"><option v-for="m in geodataModes" :key="m" :value="m">{{ t("general.gdm_" + m) }}</option></select>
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
    <PrefRow :title="t('advanced.tcp_concurrent')" :hint="t('advanced.tcp_concurrent_hint')">
      <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.advanced['tcp-concurrent']" :aria-label="t('advanced.tcp_concurrent')" />
    </PrefRow>
    <PrefRow :title="t('advanced.unified_delay')" :hint="t('advanced.unified_delay_hint')">
      <input type="checkbox" role="switch" class="ce-switch" v-model="cfg.advanced['unified-delay']" :aria-label="t('advanced.unified_delay')" />
    </PrefRow>
    <PrefRow :title="t('profile_failover.title')" :hint="failoverHint" wide>
      <template #default="{ label }">
        <select
        v-model="backupSelection"
        class="ce-select"
        :aria-label="label"
        :disabled="profilesStore.failover?.active != null"
        style="width: min(100%, 300px)"
        @change="onBackupChange(($event.target as HTMLSelectElement).value)"
      >
        <option value="">{{ t("profile_failover.none") }}</option>
        <option v-for="profile in backupProfiles" :key="profile.name" :value="profile.name">{{ profile.name }}</option>
      </select>
      </template>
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
          class="ce-select"
          :aria-label="t('per_app.mode')"
          style="width: 160px"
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
    <PrefRow :title="t('geodata.title')">
      <div class="geo-row">
        <span v-if="geoStore.status" class="geo-status" role="status">
          GeoIP: {{ geoSize(geoStore.status.geoip) }} · GeoSite: {{ geoSize(geoStore.status.geosite) }}
        </span>
        <input type="checkbox" role="switch" class="ce-switch" v-model="cfg['geo-auto-update']" :aria-label="t('general.geo_auto_update')" />
        <span class="geo-ctl-label">{{ t("geodata.auto_switch") }}</span>
        <CeButton :loading="geoStore.updating" @click="onUpdateGeo">
          {{ t("geodata.update_btn") }}
        </CeButton>
      </div>
    </PrefRow>
  </PrefList>
</template>

<style scoped>
/* 整组控件右对齐（状态信息也在组内，随组靠右）；窄屏换行。 */
.geo-row {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--ce-space-3);
  flex-wrap: wrap;
}

.geo-status {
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

.geo-ctl-label {
  font: var(--ce-type-callout);
  color: var(--ce-text-secondary);
  margin-left: calc(var(--ce-space-2) * -1);
}
</style>