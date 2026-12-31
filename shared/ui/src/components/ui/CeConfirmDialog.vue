<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import { confirmState, settleConfirm } from "@/composables/useConfirm";

const confirmButton = ref<HTMLButtonElement | null>(null);
const cancelButton = ref<HTMLButtonElement | null>(null);

watch(
  () => confirmState.current,
  async (current) => {
    if (!current) return;
    await nextTick();
    (current.danger ? cancelButton.value : confirmButton.value)?.focus();
  },
);

function onKeydown(event: KeyboardEvent) {
  if (!confirmState.current) return;
  if (event.key === "Escape") {
    event.preventDefault();
    settleConfirm(false);
  }
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="confirmState.current"
      class="ce-confirm-overlay"
      @keydown="onKeydown"
      @click.self="settleConfirm(false)"
    >
      <div
        class="ce-confirm"
        role="alertdialog"
        aria-modal="true"
        :aria-label="confirmState.current.title"
        :class="`ce-confirm--${confirmState.current.type}`"
      >
        <h2 class="ce-confirm__title">{{ confirmState.current.title }}</h2>
        <p class="ce-confirm__message">{{ confirmState.current.message }}</p>
        <div class="ce-confirm__actions">
          <button
            ref="cancelButton"
            type="button"
            class="ce-confirm__btn"
            @click="settleConfirm(false)"
          >
            {{ confirmState.current.cancelText }}
          </button>
          <button
            ref="confirmButton"
            type="button"
            class="ce-confirm__btn ce-confirm__btn--primary"
            :class="{ 'ce-confirm__btn--danger': confirmState.current.danger }"
            @click="settleConfirm(true)"
          >
            {{ confirmState.current.confirmText }}
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.ce-confirm-overlay {
  position: fixed;
  inset: 0;
  z-index: 3000;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: var(--ce-space-4);
  background: var(--ce-scrim);
}

.ce-confirm {
  width: min(100%, 420px);
  padding: var(--ce-space-5);
  border: 1px solid var(--ce-border);
  border-radius: var(--ce-radius-lg);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  box-shadow: var(--ce-shadow-e3);
}

.ce-confirm__title {
  margin: 0 0 var(--ce-space-2);
  font-size: 15px;
  font-weight: 600;
}

.ce-confirm__message {
  margin: 0 0 var(--ce-space-4);
  font-size: 13px;
  line-height: 1.6;
  color: var(--ce-text-secondary);
  overflow-wrap: anywhere;
}

.ce-confirm__actions {
  display: flex;
  justify-content: flex-end;
  gap: var(--ce-space-2);
}

.ce-confirm__btn {
  height: 32px;
  padding: 0 var(--ce-space-3);
  border: 1px solid var(--ce-border);
  border-radius: var(--ce-radius-md);
  background: transparent;
  color: var(--ce-text-primary);
  font: inherit;
  font-size: 13px;
  cursor: pointer;
}

.ce-confirm__btn:hover {
  background: var(--ce-fill-hover);
}

.ce-confirm__btn--primary {
  border-color: var(--ce-accent-bg);
  background: var(--ce-accent-bg);
  color: var(--ce-on-accent);
}

.ce-confirm__btn--primary:hover {
  border-color: var(--ce-accent-bg-hover);
  background: var(--ce-accent-bg-hover);
}

.ce-confirm__btn--danger {
  border-color: var(--ce-danger-bg);
  background: var(--ce-danger-bg);
}

.ce-confirm__btn--danger:hover {
  border-color: var(--ce-danger-bg-hover);
  background: var(--ce-danger-bg-hover);
}

.ce-confirm__btn:focus-visible {
  outline: 2px solid var(--ce-accent-fg);
  outline-offset: 2px;
}
</style>
