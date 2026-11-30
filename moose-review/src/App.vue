<script setup lang="ts">
import { computed, onMounted, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AppHeader from './components/AppHeader.vue'
import Notice from './components/Notice.vue'
import { load, loadWorkspaces, openingWorkspace, stopSort, store, whenSwitched } from './store'

const route = useRoute()
const router = useRouter()
const onWorkspaces = computed(() => route.name === 'workspaces')
const opening = computed(() => (store.ws?.opening && !store.ws.opening.error ? store.ws.opening : null))
const pct = computed(() => (opening.value?.total ? (100 * opening.value.done) / opening.value.total : 0))
const job = computed(() => (store.ws?.job?.running ? store.ws.job : null))
const jobPct = computed(() => (job.value?.total ? (100 * job.value.done) / job.value.total : 0))
/** "1.4 photos/s, about 2 h 05 min left", once there's enough to go on */
const jobPace = computed(() => {
  const j = job.value
  if (!j || !j.total || j.done < 3 || j.secs < 3) return ''
  const rate = j.done / j.secs
  const left = (j.total - j.done) / rate
  const h = Math.floor(left / 3600)
  const m = Math.round((left % 3600) / 60)
  const eta = left < 60 ? 'under a minute' : h ? `about ${h} h ${String(m).padStart(2, '0')} min` : `about ${m} min`
  return `${rate < 10 ? rate.toFixed(1) : Math.round(rate)}/s, ${eta} left`
})

// another workspace is open now: its photos have other numbers, so start from its grid
whenSwitched(() => router.push('/'))

// with nothing open (and nothing being opened), the workspaces are the only page that works
watch(
  () => store.noWorkspace && !opening.value,
  (none) => {
    if (none && !onWorkspaces.value) router.replace('/workspaces')
  },
)

onMounted(async () => {
  const ws = await loadWorkspaces()
  if (ws?.current !== null && ws?.current !== undefined) await load()
  else if (ws) store.noWorkspace = true
})
</script>

<template>
  <AppHeader />
  <Notice />
  <div v-if="opening" class="opening card" role="status">
    <div class="row">
      <strong>Opening {{ openingWorkspace()?.name }}</strong>
      <span class="hint grow">{{ opening.phase || 'starting' }}<template v-if="opening.total">: {{ opening.done.toLocaleString() }} / {{ opening.total.toLocaleString() }}</template></span>
    </div>
    <div class="track" :class="{ busy: !opening.total }"><div :style="{ width: opening.total ? pct + '%' : '30%' }" /></div>
    <p v-if="opening.phase.startsWith('reading new')" class="hint">
      Photos are read in full only the first time; after that, opening this workspace is quick.
    </p>
  </div>
  <div v-if="job" class="opening card" role="status">
    <div class="row">
      <strong>moosevision is sorting</strong>
      <span class="hint grow">
        {{ job.phase }}<template v-if="job.total">: {{ job.done.toLocaleString() }} / {{ job.total.toLocaleString() }}</template>
        <template v-if="jobPace"> · {{ jobPace }}</template>
      </span>
      <button :disabled="job.stopping" @click="stopSort">{{ job.stopping ? 'Stopping…' : 'Stop' }}</button>
    </div>
    <div class="track" :class="{ busy: !job.total }"><div :style="{ width: job.total ? jobPct + '%' : '30%' }" /></div>
    <p class="hint">
      Labels can't be changed until it's done. Stopping keeps the photos labelled so far<template v-if="job.notes.length">
        · <span class="warn">{{ job.notes.length }} problem(s) so far</span></template>.
    </p>
  </div>
  <RouterView v-if="onWorkspaces" />
  <main v-else-if="store.loadError" class="empty">
    <p>Couldn't load the photos: {{ store.loadError }}.</p>
    <p class="hint">Is <code>moosevision serve</code> running?</p>
    <button @click="load(true)">Try again</button>
  </main>
  <main v-else-if="!store.meta" class="empty">
    <p class="hint">{{ opening ? 'The photos appear when the workspace is open.' : 'Loading photos…' }}</p>
  </main>
  <RouterView v-else />
</template>

<style scoped>
.opening { margin: 10px 16px 0; display: flex; flex-direction: column; gap: 6px; }
.opening p { margin: 0; }
.track { height: 6px; background: var(--line); border-radius: 3px; overflow: hidden; }
.track div { height: 100%; background: var(--accent); transition: width .3s; }
.track.busy div { animation: slide 1.2s ease-in-out infinite; }
@keyframes slide { from { margin-left: -30%; } to { margin-left: 100%; } }
</style>
