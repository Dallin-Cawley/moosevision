<script setup lang="ts">
import { computed, ref } from 'vue'
import { applyToFolders, exportAll, store } from '../store'

const zip = ref(false)
const meta = computed(() => store.meta)
const done = computed(() => (meta.value && meta.value.total ? (100 * meta.value.manual) / meta.value.total : 0))

function onExport() {
  const pending = meta.value?.pending ?? 0
  const first = pending ? `The ${pending} change(s) not yet in the folders are applied first. ` : ''
  if (confirm(`${first}Export makes the event folders real copies with each photo's labels as XMP keywords. Your original photos aren't changed.`))
    exportAll(zip.value)
}
</script>

<template>
  <header class="bar">
    <RouterLink to="/" class="brand">moose-review</RouterLink>
    <template v-if="meta">
      <div class="progress" :title="`${meta.manual} of ${meta.total} photos labelled by hand`">
        <span class="hint">{{ meta.manual }} / {{ meta.total }} labelled by hand</span>
        <div class="track"><div :style="{ width: done + '%' }" /></div>
      </div>
      <span class="grow" />
      <span class="hint pending" :class="{ warn: meta.pending }">
        {{ meta.pending ? `${meta.pending} change${meta.pending === 1 ? '' : 's'} not in the folders yet` : 'Folders up to date' }}
      </span>
      <button
        class="primary"
        :disabled="!!store.busy || !meta.pending"
        title="Re-sort the event folders, events.csv and results.jsonl from the labels. No models run."
        @click="applyToFolders"
      >
        {{ store.busy === 'apply' ? 'Applying…' : 'Apply to folders' }}
      </button>
      <span class="export">
        <button :disabled="!!store.busy" title="Copies of the event folders with the labels embedded as XMP keywords" @click="onExport">
          {{ store.busy === 'export' ? 'Exporting…' : 'Export with labels' }}
        </button>
        <label class="hint"><input v-model="zip" type="checkbox" /> zip</label>
      </span>
    </template>
  </header>
</template>

<style scoped>
.bar {
  position: sticky; top: 0; z-index: 20; display: flex; align-items: center; gap: 10px 16px; flex-wrap: wrap;
  padding: 8px 16px; background: var(--bg); border-bottom: 1px solid var(--line);
}
.brand { font-weight: 650; color: inherit; text-decoration: none; }
.progress { display: flex; flex-direction: column; gap: 2px; min-width: 180px; }
.track { height: 5px; background: var(--line); border-radius: 3px; overflow: hidden; }
.track div { height: 100%; background: var(--accent); transition: width .2s; }
.export { display: inline-flex; align-items: center; gap: 6px; }
</style>
