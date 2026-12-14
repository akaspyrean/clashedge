<script setup lang="ts">
// 轻量下拉菜单：替代 Element Plus Dropdown。
// 默认插槽为触发器，`#menu` 插槽为菜单内容（使用 <button class="ce-menu-item">）。
// 点击外部、Esc、点击任一菜单项都会关闭。
import { onBeforeUnmount, onMounted, ref } from "vue";

const open = ref(false);
const root = ref<HTMLElement | null>(null);

function toggle() {
  open.value = !open.value;
}

function close() {
  open.value = false;
}

function onDocumentClick(event: MouseEvent) {
  if (root.value && !root.value.contains(event.target as Node)) close();
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === "Escape") close();
}

onMounted(() => document.addEventListener("click", onDocumentClick));
onBeforeUnmount(() => document.removeEventListener("click", onDocumentClick));
</script>

<template>
  <div ref="root" class="ce-dropdown" @keydown="onKeydown">
    <div class="ce-dropdown__trigger" @click="toggle">
      <slot />
    </div>
    <div v-if="open" class="ce-dropdown__menu" role="menu" @click="close">
      <slot name="menu" />
    </div>
  </div>
</template>

<style scoped>
.ce-dropdown {
  position: relative;
  display: inline-flex;
}

.ce-dropdown__menu {
  position: absolute;
  right: 0;
  top: calc(100% + 4px);
  z-index: 1500;
  min-width: 160px;
  padding: var(--ce-space-1);
  border: 1px solid var(--ce-border);
  border-radius: var(--ce-radius-md);
  background: var(--ce-bg-surface);
  box-shadow: var(--ce-shadow-md, 0 8px 24px rgb(0 0 0 / 18%));
}
</style>
