<!-- src/components/StatusBanner.vue - 页面顶部横幅（核心错误 / 配置降级等）统一外观。
     role="alert"：读屏器会立即朗读。
     原生实现替代 el-alert：同样的语义与外观，不引入整个组件库依赖。 -->
<script setup lang="ts">
defineProps<{
  title: string;
  type?: "info" | "success" | "warning" | "error";
}>();
</script>

<template>
  <div
    class="status-banner"
    :class="`status-banner--${type ?? 'warning'}`"
    role="alert"
  >
    <span class="status-banner__title">{{ title }}</span>
    <div v-if="$slots.default" class="status-banner__body">
      <slot />
    </div>
  </div>
</template>

<style scoped>
.status-banner {
  margin-bottom: var(--ce-space-3);
  overflow-wrap: anywhere;
  padding: var(--ce-space-3) var(--ce-space-4);
  border: 1px solid var(--ce-border);
  border-left: 3px solid var(--ce-warning-fg);
  border-radius: var(--ce-radius-md);
  background: var(--ce-bg-surface);
  color: var(--ce-text-primary);
  font-size: 13px;
  line-height: 1.5;
}

.status-banner--error {
  border-left-color: var(--ce-danger-fg);
}

.status-banner--success {
  border-left-color: var(--ce-success-fg);
}

.status-banner--info {
  border-left-color: var(--ce-accent-fg);
}

.status-banner__title {
  font-weight: 500;
}

.status-banner__body {
  margin-top: 2px;
  color: var(--ce-text-secondary);
}
</style>
