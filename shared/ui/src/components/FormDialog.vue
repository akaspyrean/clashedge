<!-- src/components/FormDialog.vue - 表单对话框：统一宽度、页脚（取消 / 提交）、提交中状态。
     自研遮罩对话框：Esc / 点击遮罩关闭，打开后聚焦面板，关闭后焦点回到触发元素，
     标题通过 aria-labelledby 命名对话框。 -->
<script setup lang="ts">
import { nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import CeButton from "@/components/ui/CeButton.vue";

const props = withDefaults(
  defineProps<{
    modelValue: boolean;
    title: string;
    /** 提交按钮文案；缺省"保存" */
    submitLabel?: string;
    submitting?: boolean;
    submitDisabled?: boolean;
    /** 不需要提交（只读展示）时隐藏提交按钮 */
    hideSubmit?: boolean;
  }>(),
  { submitLabel: undefined, submitting: false, submitDisabled: false, hideSubmit: false },
);
const emit = defineEmits<{
  (e: "update:modelValue", v: boolean): void;
  (e: "submit"): void;
  (e: "open"): void;
}>();
const { t } = useI18n();

const panel = ref<HTMLElement | null>(null);
const titleId = `ce-dialog-title-${Math.random().toString(36).slice(2, 9)}`;
let previouslyFocused: HTMLElement | null = null;

watch(
  () => props.modelValue,
  async (open) => {
    if (open) {
      previouslyFocused = document.activeElement as HTMLElement | null;
      emit("open");
      await nextTick();
      panel.value?.focus();
    } else {
      previouslyFocused?.focus?.();
      previouslyFocused = null;
    }
  },
);

onBeforeUnmount(() => {
  previouslyFocused?.focus?.();
});

function close() {
  emit("update:modelValue", false);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    close();
  }
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="modelValue"
      class="ce-dialog-overlay"
      @keydown="onKeydown"
      @click.self="close"
    >
      <div
        ref="panel"
        class="ce-dialog"
        role="dialog"
        aria-modal="true"
        :aria-labelledby="titleId"
        tabindex="-1"
      >
        <header class="ce-dialog__header">
          <h2 :id="titleId" class="ce-dialog__title">{{ title }}</h2>
        </header>
        <div class="ce-dialog__body">
          <slot />
        </div>
        <footer class="ce-dialog__footer">
          <CeButton @click="close">{{ t("profiles.cancel") }}</CeButton>
          <CeButton
            v-if="!hideSubmit"
            type="primary"
            :loading="submitting"
            :disabled="submitDisabled"
            @click="emit('submit')"
          >
            {{ submitLabel ?? t("profiles.save") }}
          </CeButton>
        </footer>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.ce-dialog-overlay {
  position: fixed;
  inset: 0;
  z-index: 2000;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: var(--ce-space-4);
  background: rgb(0 0 0 / 45%);
}

.ce-dialog {
  width: min(640px, calc(100vw - 32px));
  max-height: calc(100vh - 64px);
  display: flex;
  flex-direction: column;
  border: 1px solid var(--ce-border);
  border-radius: var(--ce-radius-lg);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  box-shadow: var(--ce-shadow-lg, 0 12px 32px rgb(0 0 0 / 25%));
  outline: none;
}

.ce-dialog__header {
  padding: var(--ce-space-4) var(--ce-space-5) 0;
}

.ce-dialog__title {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
}

.ce-dialog__body {
  padding: var(--ce-space-4) var(--ce-space-5);
  overflow: auto;
}

.ce-dialog__footer {
  display: flex;
  justify-content: flex-end;
  gap: var(--ce-space-2);
  padding: 0 var(--ce-space-5) var(--ce-space-4);
}
</style>
