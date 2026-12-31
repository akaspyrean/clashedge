<!-- src/components/PrefRow.vue - 偏好行：标题(+副文本) 居左、控件 居右。
     无障碍：行本身是 role="group"，由标题 aria-labelledby 命名；控件通过作用域插槽拿到
     `label`（标题文本）/ `hintId`，用于 `:aria-label` / `aria-describedby`，
     这样读屏器读到的是「语言 下拉框」而不是一个无名控件。 -->
<script setup lang="ts">
import { useId } from "vue";

defineProps<{
  title: string;
  hint?: string;
  wide?: boolean;
}>();

const uid = useId();
const labelId = `pref-${uid}-label`;
const hintId = `pref-${uid}-hint`;
</script>

<template>
  <div class="pref-row" :class="{ 'pref-row-wide': wide }" role="group" :aria-labelledby="labelId">
    <div class="pref-info">
      <div :id="labelId" class="pref-title">{{ title }}</div>
      <div v-if="hint" :id="hintId" class="pref-hint">{{ hint }}</div>
      <slot name="info" />
    </div>
    <div class="pref-control" :class="{ 'pref-control-wide': wide }">
      <slot :label="title" :hint-id="hint ? hintId : undefined" />
    </div>
  </div>
</template>

<style scoped>
.pref-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: var(--ce-space-4);
  padding: var(--ce-space-3) 0;
  min-height: var(--ce-row-h);
}

.pref-row-wide {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1.15fr);
  align-items: center;
}

.pref-row-wide .pref-control-wide {
  justify-content: flex-end;
}

@media (max-width: 599px) {
  .pref-row-wide {
    grid-template-columns: minmax(0, 1fr);
    row-gap: var(--ce-space-2);
  }

  .pref-row-wide .pref-control-wide {
    justify-content: flex-start;
  }
}

.pref-row.pref-hit {
  margin: 0 calc(var(--ce-space-5) * -1);
  padding-right: var(--ce-space-5);
  padding-left: var(--ce-space-5);
  border-radius: var(--ce-radius-md);
  background: var(--ce-accent-soft);
}

.pref-info {
  min-width: 0;
}

.pref-title {
  font: var(--ce-type-body-strong);
  color: var(--ce-text-primary);
}

.pref-hint {
  margin-top: var(--ce-space-1);
  font: var(--ce-type-caption);
  color: var(--ce-text-tertiary);
}

.pref-control {
  flex: none;
  display: flex;
  justify-content: flex-end;
  flex-wrap: wrap;
  gap: var(--ce-space-2);
}

.pref-control-wide {
  flex: 1;
  min-width: 0;
}
</style>
