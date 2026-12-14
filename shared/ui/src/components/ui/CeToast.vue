<script setup lang="ts">
// 全局提示容器：渲染 useToast 的队列。
import { dismissToast, toasts } from "@/composables/useToast";
</script>

<template>
  <Teleport to="body">
    <div class="ce-toasts" aria-live="polite" aria-atomic="false">
      <TransitionGroup name="ce-toast">
        <div
          v-for="item in toasts"
          :key="item.id"
          class="ce-toast"
          :class="`ce-toast--${item.type}`"
          :role="item.type === 'error' ? 'alert' : 'status'"
        >
          <div class="ce-toast__body">
            <strong v-if="item.title" class="ce-toast__title">{{ item.title }}</strong>
            <span class="ce-toast__message">{{ item.message }}</span>
          </div>
          <button
            type="button"
            class="ce-toast__close"
            aria-label="close"
            @click="dismissToast(item.id)"
          >
            ×
          </button>
        </div>
      </TransitionGroup>
    </div>
  </Teleport>
</template>

<style scoped>
.ce-toasts {
  position: fixed;
  top: 44px;
  right: 16px;
  z-index: 4000;
  display: flex;
  flex-direction: column;
  gap: var(--ce-space-2);
  max-width: min(360px, calc(100vw - 32px));
  pointer-events: none;
}

.ce-toast {
  display: flex;
  align-items: flex-start;
  gap: var(--ce-space-2);
  padding: var(--ce-space-2) var(--ce-space-3);
  border: 1px solid var(--ce-border);
  border-left: 3px solid var(--ce-accent-fg);
  border-radius: var(--ce-radius-md);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  font-size: 13px;
  box-shadow: var(--ce-shadow-md, 0 8px 24px rgb(0 0 0 / 18%));
  pointer-events: auto;
}

.ce-toast--success {
  border-left-color: var(--ce-success-fg);
}

.ce-toast--error {
  border-left-color: var(--ce-danger-fg);
}

.ce-toast--warning {
  border-left-color: var(--ce-warning-fg);
}

.ce-toast__body {
  display: flex;
  flex-direction: column;
  gap: 2px;
  overflow-wrap: anywhere;
}

.ce-toast__title {
  font-weight: 600;
}

.ce-toast__close {
  margin-left: auto;
  border: 0;
  background: transparent;
  color: var(--ce-text-tertiary);
  font-size: 16px;
  line-height: 1;
  cursor: pointer;
}

.ce-toast-enter-active,
.ce-toast-leave-active {
  transition: opacity var(--ce-dur-fast) ease, transform var(--ce-dur-fast) ease;
}

.ce-toast-enter-from,
.ce-toast-leave-to {
  opacity: 0;
  transform: translateY(-4px);
}
</style>
