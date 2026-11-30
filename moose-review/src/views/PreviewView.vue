<script setup lang="ts">
// Every photo as a thumbnail, filtered. Click one to label it; Ctrl/⌘- or Shift-click to select
// several and label them together.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { thumbUrl } from '../api'
import LabelPicker from '../components/LabelPicker.vue'
import { counts, corrected, fromQuery, lookReason, needsLook, NO_FILTERS, select, toQuery, type Filters } from '../filters'
import { setLabels, store } from '../store'
import type { Photo } from '../types'

const route = useRoute()
const router = useRouter()

const filters = computed(() => fromQuery(route.query))
function set(patch: Partial<Filters>) {
  router.replace({ query: toQuery({ ...filters.value, ...patch }) })
}
const active = computed(() => Object.keys(toQuery(filters.value)).length > 0)

const shown = computed(() => select(store.photos, filters.value))

// A workspace can hold hundreds of thousands of photos: tiles are drawn a batch at a time, more as
// you scroll down. Filters, counts and selection still cover every photo shown.
const BATCH = 300
const limit = ref(BATCH)
watch(filters, () => (limit.value = BATCH))
const drawn = computed(() => shown.value.slice(0, limit.value))
const siteTotals = computed(() => {
  const n = new Map<string, number>()
  for (const p of shown.value) n.set(p.site ?? 'Photos', (n.get(p.site ?? 'Photos') ?? 0) + 1)
  return n
})
const groups = computed(() => {
  const out: { site: string; photos: Photo[] }[] = []
  for (const p of drawn.value) {
    const site = p.site ?? 'Photos'
    if (out.at(-1)?.site !== site) out.push({ site, photos: [] })
    out.at(-1)!.photos.push(p)
  }
  return out
})
const more = ref<HTMLElement | null>(null)
let observer: IntersectionObserver | undefined
watch(more, (el, old) => {
  if (old) observer?.unobserve(old)
  if (el) observer?.observe(el)
})
const lookCount = computed(() => shown.value.filter(needsLook).length)

const vocabOrder = (m: Map<string, number>) => {
  const vocab = store.meta?.vocab ?? []
  const at = (l: string) => (vocab.includes(l) ? vocab.indexOf(l) : 1e9)
  return [...m].sort((a, b) => at(a[0]) - at(b[0]) || a[0].localeCompare(b[0]))
}
const siteOptions = computed(() => [...counts(store.photos, filters.value, 'site')])
const labelOptions = computed(() => vocabOrder(counts(store.photos, filters.value, 'label')))
const folderOptions = computed(() => [...counts(store.photos, filters.value, 'folder')].sort((a, b) => a[0].localeCompare(b[0])))
const withCurrent = (opts: [string, number][], current: string) => (current && !opts.some(([v]) => v === current) ? [[current, 0] as [string, number], ...opts] : opts)

// ------------------------------------------------------------ selection
const selected = ref(new Set<number>())
const anchor = ref<number | null>(null)
const bulkPick = ref<string[]>([])

function open(p: Photo) {
  router.push({ name: 'photo', params: { id: p.id }, query: route.query })
}

function onTile(e: MouseEvent, p: Photo) {
  const list = shown.value
  if (e.shiftKey && anchor.value !== null) {
    const a = list.findIndex((x) => x.id === anchor.value)
    const b = list.findIndex((x) => x.id === p.id)
    if (a >= 0 && b >= 0) {
      const next = new Set(selected.value)
      for (const x of list.slice(Math.min(a, b), Math.max(a, b) + 1)) next.add(x.id)
      selected.value = next
      return
    }
  }
  if (e.ctrlKey || e.metaKey || e.shiftKey || selected.value.size) {
    const next = new Set(selected.value)
    if (next.has(p.id)) next.delete(p.id)
    else next.add(p.id)
    selected.value = next
    anchor.value = p.id
    return
  }
  open(p)
}

function selectAll() {
  selected.value = new Set(shown.value.map((p) => p.id))
}
function clearSelection() {
  selected.value = new Set()
  bulkPick.value = []
  anchor.value = null
}

async function bulk(labels: string[] | null) {
  const ids = [...selected.value]
  if (labels === null && !confirm(`Drop your labels on ${ids.length} photo(s), so moosevision's count again?`)) return
  if (await setLabels(ids, labels)) clearSelection()
}

// filters change what's shown: drop selected photos that are no longer visible
watch(shown, (list) => {
  const visible = new Set(list.map((p) => p.id))
  const kept = [...selected.value].filter((id) => visible.has(id))
  if (kept.length !== selected.value.size) selected.value = new Set(kept)
})

function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && selected.value.size) clearSelection()
}

// back from the label page: show the photo you were on
onMounted(async () => {
  window.addEventListener('keydown', onKey)
  observer = new IntersectionObserver((e) => {
    if (e.some((x) => x.isIntersecting)) limit.value += BATCH
  }, { rootMargin: '1500px' })
  if (more.value) observer.observe(more.value)
  const at = route.hash.match(/^#p(\d+)$/)
  if (at) {
    // draw far enough to reach that photo
    const i = shown.value.findIndex((p) => p.id === Number(at[1]))
    if (i >= limit.value) limit.value = i + BATCH
    await nextTick()
    document.getElementById(`p${at[1]}`)?.scrollIntoView({ block: 'center' })
  }
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKey)
  observer?.disconnect()
})

const badge = (p: Photo) =>
  p.source === 'manual'
    ? { text: corrected(p) ? 'corrected' : 'checked', cls: 'manual', title: 'Labelled by hand' }
    : p.source === 'none'
      ? { text: 'no labels', cls: 'none', title: 'moosevision has no result for this photo' }
      : needsLook(p)
        ? { text: 'look', cls: 'look', title: lookReason(p) }
        : null
const time = (p: Photo) => (p.taken ? p.taken.replace('T', ' ') : 'no capture time')
const file = (p: Photo) => p.rel.split('/').at(-1)
</script>

<template>
  <section class="filters">
    <label>
      Site
      <select :value="filters.site" @change="set({ site: ($event.target as HTMLSelectElement).value, folder: '' })">
        <option value="">all ({{ store.photos.length }})</option>
        <option v-for="[s, n] in withCurrent(siteOptions, filters.site)" :key="s" :value="s">{{ s }} ({{ n }})</option>
      </select>
    </label>
    <label>
      Label
      <select :value="filters.label" @change="set({ label: ($event.target as HTMLSelectElement).value })">
        <option value="">any</option>
        <option v-for="[l, n] in withCurrent(labelOptions, filters.label)" :key="l" :value="l">{{ l }} ({{ n }})</option>
      </select>
    </label>
    <label>
      Labelled by
      <select :value="filters.source" @change="set({ source: ($event.target as HTMLSelectElement).value as Filters['source'] })">
        <option value="">anyone</option>
        <option value="moosevision">moosevision only (not checked yet)</option>
        <option value="manual">you (checked or corrected)</option>
        <option value="corrected">you, changing moosevision's labels</option>
        <option value="none">nobody (no labels)</option>
      </select>
    </label>
    <label>
      Folder
      <select :value="filters.folder" @change="set({ folder: ($event.target as HTMLSelectElement).value })">
        <option value="">any</option>
        <option v-for="[f, n] in withCurrent(folderOptions, filters.folder)" :key="f" :value="f">{{ f }} ({{ n }})</option>
      </select>
    </label>
    <label class="check" title="Not yet labelled by hand, and moosevision was unsure, couldn't name the animal, or took a label from other photos">
      <input type="checkbox" :checked="filters.look" @change="set({ look: ($event.target as HTMLInputElement).checked })" />
      needs a look
    </label>
    <label class="check" title="Photos whose folders change when you apply">
      <input type="checkbox" :checked="filters.pending" @change="set({ pending: ($event.target as HTMLInputElement).checked })" />
      not applied
    </label>
    <input
      type="search"
      placeholder="file name…"
      aria-label="Search file names"
      :value="filters.q"
      @change="set({ q: ($event.target as HTMLInputElement).value.trim() })"
    />
    <button v-if="active" @click="router.replace({ query: toQuery(NO_FILTERS) })">Clear filters</button>
    <span class="grow" />
    <span class="hint">{{ shown.length }} photo{{ shown.length === 1 ? '' : 's' }} · {{ lookCount }} need a look</span>
  </section>

  <p v-if="!shown.length" class="empty hint">No photos match these filters.</p>

  <section v-for="g in groups" :key="g.site" class="group">
    <h2 v-if="groups.length > 1 || g.site !== 'Photos'">{{ g.site }} <span class="hint">{{ siteTotals.get(g.site) }}</span></h2>
    <div class="grid">
      <button
        v-for="p in g.photos"
        :id="`p${p.id}`"
        :key="p.id"
        class="tile"
        :class="{ selected: selected.has(p.id), pending: !p.applied }"
        :title="`${p.rel}\n${time(p)}${p.folder ? '\n→ ' + p.folder : ''}`"
        @click="onTile($event, p)"
      >
        <img :src="thumbUrl(p)" loading="lazy" decoding="async" alt="" />
        <span v-if="badge(p)" class="badge" :class="badge(p)!.cls" :title="badge(p)!.title">{{ badge(p)!.text }}</span>
        <span class="tick" aria-hidden="true">{{ selected.has(p.id) ? '✓' : '' }}</span>
        <span class="labels">
          <span v-for="l in p.labels" :key="l" class="chip" :class="{ manual: p.source === 'manual' }">{{ l }}</span>
        </span>
        <span class="caption"><span>{{ file(p) }}</span><span>{{ time(p).slice(5, 16) }}</span></span>
      </button>
    </div>
  </section>

  <div v-if="limit < shown.length" ref="more" class="more hint">
    Showing {{ drawn.length.toLocaleString() }} of {{ shown.length.toLocaleString() }} · more as you scroll
  </div>
  <aside v-if="selected.size" class="bulk card">
    <div class="row">
      <strong>{{ selected.size }} selected</strong>
      <span class="hint">Shift-click selects a range · Esc clears</span>
      <span class="grow" />
      <button @click="selectAll">Select all {{ shown.length }} shown</button>
      <button @click="clearSelection">Clear</button>
    </div>
    <LabelPicker v-model="bulkPick" />
    <div class="row actions">
      <button class="primary" :disabled="!bulkPick.length" @click="bulk(bulkPick)">
        Label {{ selected.size }} photo{{ selected.size === 1 ? '' : 's' }}: {{ bulkPick.join(', ') || '…' }}
      </button>
      <button @click="bulk(null)">Back to moosevision's labels</button>
    </div>
  </aside>
</template>

<style scoped>
.filters {
  display: flex; flex-wrap: wrap; align-items: center; gap: 8px 14px;
  padding: 8px 16px; background: var(--bg); border-bottom: 1px solid var(--line); font-size: 13px;
}
.filters label { display: inline-flex; align-items: center; gap: 6px; color: var(--muted); }
.filters select { max-width: 17em; }
.filters .check { color: var(--fg); }
.group { padding: 0 16px; }
h2 { font-size: 15px; font-weight: 600; margin: 18px 0 8px; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(210px, 1fr)); gap: 10px; }
.tile {
  position: relative; display: block; padding: 0; overflow: hidden; text-align: left; border-radius: 8px;
  content-visibility: auto; contain-intrinsic-size: auto 160px;
}
.tile img { display: block; width: 100%; aspect-ratio: 16 / 9; object-fit: cover; background: #000; }
.tile.pending { box-shadow: inset 0 0 0 2px var(--warn); }
.tile.selected { outline: 3px solid var(--sel); outline-offset: -3px; }
.badge {
  position: absolute; top: 6px; right: 6px; font-size: 11px; padding: 0 6px; border-radius: 8px;
  background: rgba(0, 0, 0, .65); color: #fff;
}
.badge.manual { background: var(--manual); color: #fff; }
.badge.none, .badge.look { background: #a3471b; }
.tick {
  position: absolute; top: 6px; left: 6px; width: 20px; height: 20px; border-radius: 50%; display: grid; place-items: center;
  background: rgba(0, 0, 0, .45); border: 1.5px solid #fff; color: #fff; font-size: 12px; opacity: 0;
}
.tile:hover .tick, .tile.selected .tick { opacity: 1; }
.tile.selected .tick { background: var(--sel); border-color: var(--sel); }
.labels { display: flex; flex-wrap: wrap; gap: 4px; padding: 6px 8px 0; min-height: 26px; }
.caption { display: flex; justify-content: space-between; gap: 6px; padding: 2px 8px 6px; font-size: 11px; color: var(--muted); }
.caption span:first-child { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.bulk {
  position: sticky; bottom: 12px; margin: 16px; z-index: 15; display: flex; flex-direction: column; gap: 10px;
  box-shadow: 0 6px 24px rgba(0, 0, 0, .25);
}
.actions { flex-wrap: wrap; }
.more { padding: 24px 16px 48px; text-align: center; }
</style>
