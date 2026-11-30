<script setup lang="ts">
// A small "i" that explains something next to it: shown on hover, and on keyboard focus.
defineProps<{ label?: string }>()
</script>

<template>
  <span class="info" tabindex="0" role="button" :aria-label="label ?? 'More about this'">
    <span aria-hidden="true">i</span>
    <span class="tip card" role="tooltip"><slot /></span>
  </span>
</template>

<style scoped>
.info {
  position: relative; display: inline-grid; place-items: center; width: 17px; height: 17px; flex: none;
  border: 1px solid var(--line); border-radius: 50%; background: var(--raised); color: var(--muted);
  font: italic 600 11px/1 Georgia, serif; cursor: help; user-select: none;
}
.info:hover, .info:focus-visible { border-color: var(--accent); color: var(--accent); outline: none; }
.tip {
  display: none; position: absolute; top: calc(100% + 8px); right: -8px; z-index: 40; width: max-content; max-width: min(280px, 80vw);
  font: 13px/1.45 system-ui, sans-serif; color: var(--fg); text-align: left; cursor: auto;
  box-shadow: 0 6px 24px rgba(0, 0, 0, .2);
}
.info:hover .tip, .info:focus .tip, .info:focus-within .tip { display: block; }
.tip :deep(p) { margin: 0 0 6px; }
.tip :deep(p:last-child) { margin: 0; }
</style>
