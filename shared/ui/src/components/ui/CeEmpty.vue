<script setup lang="ts">
defineProps<{ description?: string }>();
</script>

<template>
  <div class="ce-empty" role="status">
    <p v-if="description" class="ce-empty__desc">{{ description }}</p>
    <slot />
  </div>
</template>

<style scoped>
.ce-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--ce-space-2);
  padding: var(--ce-space-8) var(--ce-space-4);
  color: var(--ce-text-tertiary);
  text-align: center;
}

.ce-empty__desc {
  margin: 0;
  font-size: 13px;
}
</style>
