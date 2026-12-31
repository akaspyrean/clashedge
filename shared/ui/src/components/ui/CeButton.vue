<script setup lang="ts">
import { computed } from "vue";

const props = withDefaults(
  defineProps<{
    type?: "default" | "primary" | "warning" | "danger";
    size?: "default" | "small";
    plain?: boolean;
    text?: boolean;
    loading?: boolean;
    disabled?: boolean;
  }>(),
  {
    type: "default",
    size: "default",
    plain: false,
    text: false,
    loading: false,
    disabled: false,
  },
);

const classes = computed(() => [
  "ce-btn",
  `ce-btn--${props.type}`,
  {
    "ce-btn--small": props.size === "small",
    "ce-btn--plain": props.plain,
    "ce-btn--text": props.text,
    "ce-btn--loading": props.loading,
  },
]);
</script>

<template>
  <button
    type="button"
    :class="classes"
    :disabled="disabled || loading"
    :aria-busy="loading || undefined"
  >
    <span v-if="loading" class="ce-btn__spinner" aria-hidden="true" />
    <slot />
  </button>
</template>

<style scoped>
.ce-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: var(--ce-control-h);
  padding: 0 var(--ce-space-3);
  border: 1px solid var(--ce-border);
  border-radius: var(--ce-radius-md);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  font: inherit;
  font-size: 13px;
  line-height: 1;
  cursor: pointer;
  white-space: nowrap;
  transition:
    background-color var(--ce-dur-fast) var(--ce-ease-standard),
    border-color var(--ce-dur-fast) var(--ce-ease-standard),
    transform var(--ce-dur-fast) var(--ce-ease-spring);
}

.ce-btn:hover:not(:disabled) {
  background: var(--ce-fill-hover);
}

.ce-btn:active:not(:disabled) {
  transform: scale(0.98);
}

.ce-btn--small {
  height: var(--ce-control-h-sm);
  padding: 0 var(--ce-space-2);
  font-size: 12px;
}

.ce-btn--primary {
  border-color: var(--ce-accent-bg);
  background: var(--ce-accent-bg);
  color: var(--ce-on-accent);
}

.ce-btn--primary:hover:not(:disabled) {
  border-color: var(--ce-accent-bg-hover);
  background: var(--ce-accent-bg-hover);
}

.ce-btn--primary:active:not(:disabled) {
  border-color: var(--ce-accent-bg-press);
  background: var(--ce-accent-bg-press);
}

.ce-btn--warning {
  border-color: var(--ce-warning-fg);
  background: var(--ce-warning-soft);
  color: var(--ce-warning-fg);
}

.ce-btn--warning:hover:not(:disabled) {
  border-color: var(--ce-warning-fg);
  background: var(--ce-warning-soft-hover);
}

.ce-btn--danger {
  border-color: var(--ce-danger-bg);
  background: var(--ce-danger-bg);
  color: var(--ce-on-accent);
}

.ce-btn--danger:hover:not(:disabled) {
  border-color: var(--ce-danger-bg-hover);
  background: var(--ce-danger-bg-hover);
}

.ce-btn--plain {
  background: transparent;
}

.ce-btn--text {
  border-color: transparent;
  background: transparent;
  padding: 0 var(--ce-space-1);
}

.ce-btn--text:hover:not(:disabled) {
  background: var(--ce-fill-hover);
}

.ce-btn:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.ce-btn:focus-visible {
  outline: 2px solid var(--ce-accent-fg);
  outline-offset: 2px;
}

.ce-btn__spinner {
  width: 12px;
  height: 12px;
  border: 2px solid currentcolor;
  border-right-color: transparent;
  border-radius: 50%;
  animation: ce-btn-spin 0.7s linear infinite;
}

@keyframes ce-btn-spin {
  to {
    transform: rotate(360deg);
  }
}
</style>
