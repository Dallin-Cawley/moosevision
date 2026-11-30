<script setup lang="ts">
// One photo, large, to label. Steps through the photos the grid's filters show, in the same order.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { imageUrl } from '../api'
import LabelPicker from '../components/LabelPicker.vue'
import { arrange, corrected, fromQuery, lookReason, needsLook, toQuery } from '../filters'
import { labelForKey, order } from '../labels'
import { setLabels, store } from '../store'
import type { Photo } from '../types'

const props = defineProps<{ id: number }>()
const route = useRoute()
const router = useRouter()

const photo = computed<Photo | undefined>(() => store.photos[props.id])
const filters = computed(() => fromQuery(route.query))
// The list is fixed while you label, so a photo doesn't drop out of it (and lose your place)
// the moment you label it. It's rebuilt when the filters change.
const queue = ref<number[]>([])
function rebuild() {
  queue.value = arrange(store.photos, filters.value).map((p) => p.id)
}
// keyed on the filters' text: moving to the next photo makes a new (but equal) query object
watch(() => JSON.stringify(toQuery(filters.value)), rebuild, { immediate: true })
const pos = computed(() => queue.value.indexOf(props.id))

const pick = ref<string[]>([])
watch(photo, (p) => (pick.value = p ? [...p.labels] : []), { immediate: true })

const showBoxes = ref(localStorage.getItem('moose-review-boxes') !== '0')
watch(showBoxes, (v) => localStorage.setItem('moose-review-boxes', v ? '1' : '0'))
const skipDone = ref(localStorage.getItem('moose-review-skip') === '1')
watch(skipDone, (v) => localStorage.setItem('moose-review-skip', v ? '1' : '0'))

const vocab = computed(() => store.meta?.vocab ?? [])
const changed = computed(() => !!photo.value && (photo.value.source !== 'manual' || order(pick.value, vocab.value).join() !== photo.value.labels.join()))

function go(id: number | undefined) {
  if (id === undefined) return
  router.replace({ name: 'photo', params: { id }, query: route.query })
}
function step(by: number) {
  const q = queue.value
  if (!q.length) return
  const i = pos.value < 0 ? 0 : (pos.value + by + q.length) % q.length
  go(q[i])
}
/** The next photo in the list, past ones you labelled already if "skip" is on. */
function next() {
  const q = queue.value
  for (let k = 1; k <= q.length; k++) {
    const id = q[(Math.max(pos.value, 0) + k) % q.length]
    if (!skipDone.value || store.photos[id]?.source !== 'manual') return go(id)
  }
}
function toGrid() {
  router.push({ path: '/', query: route.query, hash: `#p${props.id}` })
}

async function save(labels = pick.value) {
  if (!photo.value || !labels.length) return
  if (await setLabels([props.id], order(labels, vocab.value))) next()
}
/** moosevision's labels are right: keep them as yours (and they stay, whatever re-sorts later). */
function accept() {
  if (photo.value?.model) save(photo.value.model.labels)
}
async function revert() {
  if (photo.value?.source === 'manual') await setLabels([props.id], null)
}

const picker = ref<InstanceType<typeof LabelPicker> | null>(null)
function onKey(e: KeyboardEvent) {
  const t = e.target as HTMLElement
  if (t.tagName === 'INPUT' || t.tagName === 'SELECT' || t.tagName === 'TEXTAREA' || e.ctrlKey || e.metaKey || e.altKey) return
  const label = labelForKey(e.key, vocab.value)
  if (label) picker.value?.pick(label)
  else if (e.key === 'Enter') save()
  else if (e.key === 'ArrowRight') step(1)
  else if (e.key === 'ArrowLeft') step(-1)
  else if (e.key === 'Escape') toGrid()
  else if (e.key === 'Delete' || e.key === 'Backspace') revert()
  else if (e.key.toLowerCase() === 'a') accept()
  else if (e.key.toLowerCase() === 'b') showBoxes.value = !showBoxes.value
  else return
  e.preventDefault()
}
onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))

// the next photo is likely next: fetch it in the background
watch(
  pos,
  (i) => {
    const q = queue.value
    const n = q.length ? store.photos[q[(i + 1) % q.length]] : undefined
    if (n) new Image().src = imageUrl(n)
  },
  { immediate: true },
)

const boxes = computed(() => {
  const p = photo.value
  if (!p?.model || !showBoxes.value) return []
  const h = 1 - (store.meta?.info_bar ?? 0)
  const weak = store.meta?.animal_threshold ?? 0.4
  return p.model.boxes.map((d) => ({
    style: { left: `${d.box[0] * 100}%`, top: `${d.box[1] * h * 100}%`, width: `${(d.box[2] - d.box[0]) * 100}%`, height: `${(d.box[3] - d.box[1]) * h * 100}%` },
    weak: d.conf < weak,
    text: `${d.label} ${d.conf.toFixed(2)}${d.top ? ' · ' + d.top : ''}`,
  }))
})

const RULES = { smoothed: 'from the neighbouring photo', carried: 'carried over from the moose photo just before', from_event: 'from the rest of its event' }
const imgError = ref(false)
watch(() => props.id, () => (imgError.value = false))
</script>

<template>
  <div v-if="!photo" class="empty">
    <p>There's no photo {{ id }}.</p>
    <RouterLink to="/">Back to all photos</RouterLink>
  </div>
  <div v-else class="page">
    <div class="stage">
      <img :key="photo.id" :src="imageUrl(photo)" alt="" @error="imgError = true" />
      <div v-for="(b, i) in boxes" :key="i" class="det" :class="{ weak: b.weak }" :style="b.style"><span>{{ b.text }}</span></div>
      <p v-if="imgError" class="imgerr">Couldn't load {{ photo.rel }}.</p>
    </div>

    <aside>
      <div class="card nav">
        <div class="row">
          <button title="Back to the grid (Esc)" @click="toGrid">← Grid <kbd>Esc</kbd></button>
          <span class="grow" />
          <button title="Previous (←)" @click="step(-1)">‹</button>
          <span class="hint">{{ pos >= 0 ? `${pos + 1} of ${queue.length}` : 'not in this view' }}</span>
          <button title="Next (→)" @click="step(1)">›</button>
        </div>
        <div class="path">{{ photo.rel }}</div>
        <div class="hint">{{ photo.taken ? photo.taken.replace('T', ' ') : 'No capture time: it can’t be sorted into an event' }}</div>
        <div class="hint">
          Folder: <code>{{ photo.folder ?? 'none (no animal)' }}</code>
          <span v-if="!photo.applied" class="warn"> · not applied yet</span>
        </div>
      </div>

      <div class="card">
        <div class="row head">
          <strong class="grow">What is in the photo?</strong>
          <span v-if="photo.source === 'manual'" class="chip manual">{{ corrected(photo) ? 'corrected by you' : 'checked by you' }}</span>
          <span v-else-if="photo.source === 'moosevision'" class="chip">moosevision's labels</span>
          <span v-else class="chip none">no labels yet</span>
        </div>
        <LabelPicker ref="picker" v-model="pick" show-keys />
        <div class="row actions">
          <button class="primary grow" :disabled="!pick.length" @click="save()">
            {{ changed ? 'Save' : 'Keep' }} &amp; next <kbd>Enter</kbd>
          </button>
          <button :disabled="photo.source !== 'manual'" title="Drop your labels: moosevision's count again" @click="revert">
            Undo mine <kbd>Del</kbd>
          </button>
        </div>
        <label class="hint skip"><input v-model="skipDone" type="checkbox" /> next skips photos labelled by hand</label>
      </div>

      <div v-if="photo.model" class="card said">
        <div class="row">
          <span class="grow">
            moosevision said <strong>{{ photo.model.labels.join(', ') }}</strong>
            <span v-if="photo.model.unsure" class="chip">unsure</span>
          </span>
          <button :disabled="photo.source === 'manual' && !corrected(photo)" title="moosevision is right: keep its labels as yours" @click="accept">
            Accept <kbd>A</kbd>
          </button>
        </div>
        <ul v-if="Object.keys(photo.model.inferred).length" class="hint">
          <li v-for="(labels, rule) in photo.model.inferred" :key="rule">{{ labels!.join(', ') }} {{ RULES[rule] }}, not seen in this photo</li>
        </ul>
        <p v-if="needsLook(photo)" class="hint warn">Worth a look: {{ lookReason(photo) }}.</p>
        <p class="hint">
          {{ photo.model.boxes.length ? `${photo.model.boxes.length} box(es) drawn; dashed ones are below the animal threshold.` : 'No boxes: moosevision found nothing.' }}
          <kbd>B</kbd> {{ showBoxes ? 'hides' : 'shows' }} them.
        </p>
      </div>
      <div v-else class="card hint">moosevision has no result for this photo{{ photo.source === 'manual' ? '' : ': only your labels will count' }}.</div>

      <p class="hint keys">
        <kbd>1</kbd>–<kbd>0</kbd> toggle labels (<code>unidentified</code> and <code>no_animal</code> stand alone) · <kbd>Enter</kbd> save &amp; next ·
        <kbd>A</kbd> accept moosevision's · <kbd>Del</kbd> undo yours · <kbd>←</kbd> <kbd>→</kbd> move · <kbd>Esc</kbd> grid. Labels are saved at once;
        <strong>Apply to folders</strong> re-sorts the event folders.
      </p>
    </aside>
  </div>
</template>

<style scoped>
.page { display: grid; grid-template-columns: minmax(0, 1fr) 360px; gap: 16px; padding: 16px; }
@media (max-width: 960px) { .page { grid-template-columns: 1fr; } }
.stage { position: relative; align-self: start; background: #000; border-radius: 8px; overflow: hidden; }
.stage img { display: block; width: 100%; height: auto; }
.det { position: absolute; border: 2px solid var(--box); pointer-events: none; }
.det.weak { border-style: dashed; }
.det span { position: absolute; left: -2px; bottom: 100%; background: var(--box); color: #000; font-size: 11px; padding: 0 4px; white-space: nowrap; }
.imgerr { position: absolute; inset: auto 0 0; margin: 0; padding: 8px; background: var(--warn-bg); color: var(--warn); }
aside { display: flex; flex-direction: column; gap: 12px; }
.nav { display: flex; flex-direction: column; gap: 4px; }
.path { font-size: 13px; word-break: break-all; }
.head { margin-bottom: 8px; }
.actions { margin-top: 10px; }
.skip { display: block; margin-top: 8px; }
.said ul { margin: 6px 0 0; padding-left: 18px; }
.said p { margin: 6px 0 0; }
.keys { line-height: 1.9; }
</style>
