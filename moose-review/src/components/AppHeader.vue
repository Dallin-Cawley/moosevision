<script setup lang="ts">
import { computed, ref } from 'vue'
import { verified } from '../filters'
import InfoPill from './InfoPill.vue'
import { clock, toggleClock } from '../timefmt'
import { applyToFolders, currentWorkspace, exportAll, startSort, store } from '../store'

const zip = ref(false)
const meta = computed(() => store.meta)
const workspace = computed(() => currentWorkspace())
const sorting = computed(() => !!store.ws?.job?.running)
/** photos without a result from the current models: the ones a sort runs the models on */
const unlabelled = computed(() => store.photos.filter((p) => !p.model && !verified(p)).length)

function onSort() {
  const n = unlabelled.value
  const engine = store.ws?.engine
  const where = engine ? (engine.gpu ? ` on the GPU (${engine.description})` : ' on the CPU, which is slow') : ''
  const what = n
    ? `moosevision runs its models${where} on the ${n.toLocaleString()} photo(s) without a result yet. That can take a long time; you can stop it, and what's done is kept.`
    : 'Every photo has a result already, so no models run.'
  if (confirm(`${what} Verified photos keep their labels. Then the photos are filed into event folders.`)) startSort()
}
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
    <button
      class="clock"
      :aria-pressed="!clock.h24"
      :title="clock.h24 ? 'Times in 24-hour form (18:57): click for 12-hour (6:57 PM)' : 'Times in 12-hour form (6:57 PM): click for 24-hour (18:57)'"
      @click="toggleClock"
    >
      {{ clock.h24 ? '24h' : '12h' }}
    </button>
    <RouterLink to="/workspaces" class="ws" :title="workspace ? `${workspace.photos}\n→ ${workspace.out}\nSwitch workspace` : 'Pick a workspace'">
      {{ workspace ? workspace.name : 'Pick a workspace' }} <span aria-hidden="true">▾</span>
    </RouterLink>
    <template v-if="meta">
      <div class="progress" :title="`${meta.manual} of ${meta.total} photos verified`">
        <span class="hint">{{ meta.manual }} / {{ meta.total }} verified</span>
        <div class="track"><div :style="{ width: done + '%' }" /></div>
      </div>
      <span class="grow" />
      <span class="hint pending" :class="{ warn: meta.pending }">
        {{ meta.pending ? `${meta.pending} change${meta.pending === 1 ? '' : 's'} not in the folders yet` : 'Folders up to date' }}
      </span>
      <button
        :disabled="!!store.busy || sorting"
        :title="unlabelled ? `Run the models on the ${unlabelled} photo(s) without a result, then file every photo into event folders` : 'File every photo into event folders'"
        @click="onSort"
      >
        {{ sorting ? 'Sorting…' : 'Run moosevision' }}<span v-if="unlabelled && !sorting" class="count">{{ unlabelled.toLocaleString() }}</span>
      </button>
      <button
        class="primary"
        :disabled="!!store.busy || sorting || !meta.pending"
        title="Re-sort the event folders, events.csv and results.jsonl from the labels. No models run."
        @click="applyToFolders"
      >
        {{ store.busy === 'apply' ? 'Applying…' : 'Apply to folders' }}
      </button>
      <span class="export">
        <span class="with-pill">
          <button :disabled="!!store.busy || sorting" @click="onExport">
            {{ store.busy === 'export' ? 'Exporting…' : 'Export with labels' }}
          </button>
          <InfoPill label="About Export with labels">
            <p><strong>Export with labels</strong> makes the event folders real copies of your photos, each with its labels written into it as keywords (XMP), so Lightroom, digiKam and other photo apps can search them.</p>
            <p>Label changes not in the folders yet are applied first. Your original photos are never changed, and <code>unsure/</code> stays as links.</p>
            <p><strong>zip</strong> also packs the result into one <code>.zip</code> file next to the output folder, for sharing. Export again after changing labels: the copies are made afresh.</p>
          </InfoPill>
        </span>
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
.ws {
  color: inherit; text-decoration: none; padding: 3px 9px; border: 1px solid var(--line); border-radius: 6px;
  background: var(--card); max-width: 22em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
}
.ws:hover { border-color: var(--accent); }
.clock { padding: 3px 8px; font-size: 13px; font-variant-numeric: tabular-nums; min-width: 3.4em; }
.progress { display: flex; flex-direction: column; gap: 2px; min-width: 180px; }
.track { height: 5px; background: var(--line); border-radius: 3px; overflow: hidden; }
.track div { height: 100%; background: var(--accent); transition: width .2s; }
.export { display: inline-flex; align-items: center; gap: 6px; }
/* the (i) sits on the button's bottom-right corner */
.with-pill { position: relative; display: inline-flex; margin-right: 6px; }
.with-pill > .info { position: absolute; right: -7px; bottom: -7px; background: var(--card); }
.count { margin-left: 6px; font-size: 11px; padding: 0 6px; border-radius: 8px; background: var(--warn-bg); color: var(--warn); }
</style>
