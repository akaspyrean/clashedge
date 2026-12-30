<!-- 设置 · 关于：版本信息、应用更新（签名清单 → 下载校验暂存 → 启动器安装，仅内置公钥的构建显示）。 -->
<script setup lang="ts">
import CeButton from "@/components/ui/CeButton.vue";
import { onMounted, onUnmounted } from "vue";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useAction } from "@/composables/useAction";
import { useConfirm } from "@/composables/useConfirm";
import { useNotify } from "@/composables/useNotify";
import { useAppStore } from "@/stores/app";
import { useCoreStore } from "@/stores/core";
import { useUpdateStore } from "@/stores/update";
import { friendlyError } from "@/errors";
import { formatAppVersion } from "@/utils/format";

const { t } = useI18n();
const appStore = useAppStore();
const coreStore = useCoreStore();
const update = useUpdateStore();
const confirm = useConfirm();
const notify = useNotify();

const discarding = useAction();

async function onCheck(silent = false) {
  try {
    const s = await update.check();
    if (!silent && s.status === "up_to_date") notify.ok(t("about.up_to_date"));
  } catch (e) {
    if (!silent) notify.error(t("about.update_failed", { error: friendlyError(e) }));
  }
}

async function onDownload() {
  try {
    const staged = await update.download();
    notify.ok(t("about.staged_ready", { version: staged.version }));
  } catch (e) {
    notify.error(t("about.update_failed", { error: friendlyError(e) }));
  }
}

async function onDiscard() {
  await discarding.run(() => update.discard(), { success: t("about.discarded_staged") });
}

async function onRestartApply() {
  if (!(await confirm(t("about.restart_apply_confirm")))) return;
  try {
    await update.restartAndApply();
  } catch (e) {
    notify.fail(e);
  }
}

let unlisten: UnlistenFn | undefined;
onMounted(async () => {
  void update.loadStaged();
  void update.loadChainReady();
  unlisten = await listen("update-available", () => void onCheck(true));
});
onUnmounted(() => unlisten?.());
</script>

<template>
  <div class="about-grid" :class="{ 'about-grid--no-update': !update.chainReady }">
    <div class="about-item pref-row" role="group" aria-labelledby="about-version-label">
      <div id="about-version-label" class="about-label">{{ t("about.version") }}</div>
      <div class="about-value">{{ formatAppVersion(appStore.version) || "—" }}</div>
    </div>
    <div class="about-item pref-row" role="group" aria-labelledby="about-core-label">
      <div id="about-core-label" class="about-label">{{ t("about.core_version") }}</div>
      <div class="about-value">{{ coreStore.status.version ?? "—" }}</div>
    </div>
    <div
      v-if="update.chainReady"
      class="about-item about-update pref-row"
      role="group"
      aria-labelledby="about-update-label"
    >
      <div class="about-update-info">
        <div id="about-update-label" class="about-label">{{ t("about.check_update") }}</div>
        <div v-if="update.staged" class="about-hint" role="status">
          {{ t("about.update_staged", { version: update.staged.version }) }}
        </div>
        <div v-else-if="update.availableVersion" class="about-hint" role="status">
          {{ t("about.new_version", { version: update.availableVersion }) }}
        </div>
        <div v-else-if="update.upToDate" class="about-hint" role="status">{{ t("about.up_to_date") }}</div>
      </div>
      <div class="about-actions">
        <CeButton
          v-if="update.availableVersion && !update.staged"
          :loading="update.downloading"
          @click="onDownload"
        >
          {{ update.downloading ? t("about.downloading") : t("about.download_btn") }}
        </CeButton>
        <CeButton v-if="!update.staged" :loading="update.checking" @click="onCheck(false)">
          {{ update.checking ? t("about.checking") : t("about.check_now") }}
        </CeButton>
        <CeButton v-if="update.staged" @click="onRestartApply">
          {{ t("about.restart_apply") }}
        </CeButton>
        <CeButton v-if="update.staged" plain :loading="discarding.busy.value" @click="onDiscard">
          {{ t("about.discard_staged") }}
        </CeButton>
      </div>
    </div>
  </div>
</template>

<style scoped>
.about-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) minmax(0, 2.4fr);
}

.about-grid--no-update {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}

.about-item {
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-1);
  min-width: 0;
  padding: 0 var(--ce-space-5);
}

.about-item:first-child {
  padding-left: 0;
}

.about-item + .about-item {
  border-left: 1px solid var(--ce-border);
}

.about-label {
  font: var(--ce-type-body-strong);
  color: var(--ce-text-primary);
}

.about-value {
  font: var(--ce-type-callout);
  color: var(--ce-text-secondary);
  font-variant-numeric: tabular-nums;
}

.about-hint {
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
}

.about-update {
  flex-direction: row;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--ce-space-3) var(--ce-space-4);
}

.about-update-info {
  display: flex;
  flex: 1 1 180px;
  flex-direction: column;
  gap: var(--ce-space-1);
  min-width: 0;
}

.about-actions {
  display: flex;
  flex: 0 1 auto;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: var(--ce-space-2);
  margin-left: auto;
}

.about-item.pref-hit {
  border-radius: var(--ce-radius-sm);
  background: var(--ce-accent-soft);
  box-shadow: 0 0 0 var(--ce-space-3) var(--ce-accent-soft);
}

@media (max-width: 749px) {
  .about-grid,
  .about-grid--no-update {
    grid-template-columns: minmax(0, 1fr);
  }

  .about-item {
    padding: 0;
  }

  .about-item + .about-item {
    margin-top: var(--ce-space-3);
    padding-top: var(--ce-space-3);
    border-top: 1px solid var(--ce-border);
    border-left: 0;
  }

  .about-update {
    flex-direction: column;
    align-items: flex-start;
  }

  .about-update-info {
    flex: 0 1 auto;
  }

  .about-actions {
    justify-content: flex-start;
    margin-left: 0;
  }
}
</style>
