<script setup lang="ts">
// The workspaces: a photos folder and the output folder it's sorted into. Open one to review it,
// or pick a new photos folder.
import { computed, onMounted, ref } from 'vue'
import { stamp } from '../timefmt'
import FolderPicker from '../components/FolderPicker.vue'
import { addWorkspace, forgetWorkspace, loadWorkspaces, openWorkspace, renameWorkspace, setWorkspaceOutput, store } from '../store'
import type { FolderListing, Workspace } from '../types'

const ws = computed(() => store.ws)
const busyOpening = computed(() => !!ws.value?.opening && !ws.value.opening.error)

// ------------------------------------------------------------ a new workspace
const adding = ref(false)
const picking = ref<'' | 'photos' | 'out'>('')
const photos = ref('')
const out = ref('')
const outEdited = ref(false)
const name = ref('')
const nameEdited = ref(false)
const saving = ref(false)

function startAdding() {
  adding.value = true
  photos.value = out.value = name.value = ''
  outEdited.value = nameEdited.value = false
  picking.value = 'photos'
}

function picked(l: FolderListing) {
  if (picking.value === 'photos') {
    photos.value = l.path
    if (!outEdited.value) out.value = l.default_out
    if (!nameEdited.value) name.value = l.path.split('/').filter(Boolean).at(-1) ?? ''
  } else {
    out.value = l.path
    outEdited.value = true
  }
  picking.value = ''
}

async function create() {
  saving.value = true
  if (await addWorkspace(photos.value, out.value, name.value)) adding.value = false
  saving.value = false
}

// ------------------------------------------------------------ the list
const renaming = ref<number | null>(null)
const newName = ref('')
function startRename(w: Workspace) {
  renaming.value = w.id
  newName.value = w.name
}
async function rename(w: Workspace) {
  if (newName.value.trim() && newName.value.trim() !== w.name) await renameWorkspace(w.id, newName.value.trim())
  renaming.value = null
}
// changing a workspace's output folder
const moving = ref<number | null>(null)
const newOut = ref('')
const browsingOut = ref(false)
function startMove(w: Workspace) {
  moving.value = w.id
  newOut.value = w.out
  browsingOut.value = false
}
async function move(w: Workspace) {
  if (newOut.value.trim() && newOut.value.trim() !== w.out && !(await setWorkspaceOutput(w.id, newOut.value.trim()))) return
  moving.value = null
}

function forget(w: Workspace) {
  if (confirm(`Forget the workspace "${w.name}"? Its photos, output folder and labels stay where they are; you can add it again later.`))
    forgetWorkspace(w.id)
}

const when = (t: string | null) => (t ? stamp(t) : 'never')
const folders = (w: Workspace) => w.photos.split(';')

onMounted(() => {
  loadWorkspaces().then((s) => {
    if (s && !s.workspaces.length) startAdding()
  })
})
</script>

<template>
  <main class="page">
    <div class="row">
      <h1 class="grow">Workspaces</h1>
      <button v-if="!adding" class="primary" @click="startAdding">New workspace…</button>
    </div>
    <p class="hint">
      A workspace is a folder of trail-camera photos and the output folder moosevision sorts them into (event folders and
      the labels, <code>labels.jsonl</code>). Your photos are never changed.
    </p>

    <section v-if="adding" class="card new">
      <h2>New workspace</h2>
      <template v-if="picking">
        <p class="hint">{{ picking === 'photos' ? 'Pick the folder with the photos. Its subfolders count too, so a folder of "Site N" folders works.' : 'Pick where the output goes.' }}</p>
        <FolderPicker
          :start="picking === 'photos' ? photos || ws?.home || undefined : out.split('/').slice(0, -1).join('/') || undefined"
          :pick-label="picking === 'photos' ? 'Use these photos' : 'Put the output here'"
          @pick="picked"
          @cancel="picking = ''; if (!photos) adding = false"
        />
      </template>
      <form v-else class="fields" @submit.prevent="create">
        <label>Photos</label>
        <div class="row">
          <code class="grow path">{{ photos }}</code>
          <button type="button" @click="picking = 'photos'">Change…</button>
        </div>
        <label for="ws-out">Output</label>
        <div class="row">
          <input id="ws-out" v-model="out" type="text" class="grow" spellcheck="false" @input="outEdited = true" />
          <button type="button" @click="picking = 'out'">Browse…</button>
        </div>
        <span />
        <span class="hint">Where the labels and event folders go. Made now if it's missing; it must be a folder you can write to.</span>
        <label for="ws-name">Name</label>
        <input id="ws-name" v-model="name" type="text" @input="nameEdited = true" />
        <span />
        <div class="row">
          <span class="grow" />
          <button type="button" @click="adding = false">Cancel</button>
          <button class="primary" type="submit" :disabled="saving || !photos || busyOpening">{{ saving ? 'Checking the photos…' : 'Create and open' }}</button>
        </div>
      </form>
    </section>

    <p v-if="ws && !ws.workspaces.length && !adding" class="empty hint">No workspaces yet.</p>
    <ul v-if="ws" class="list">
      <li v-for="w in ws.workspaces" :key="w.id" class="card" :class="{ current: w.id === ws.current }">
        <div class="row">
          <form v-if="renaming === w.id" class="row grow" @submit.prevent="rename(w)">
            <input v-model="newName" type="text" class="grow" aria-label="Workspace name" @keydown.esc="renaming = null" />
            <button type="submit">Save</button>
            <button type="button" @click="renaming = null">Cancel</button>
          </form>
          <template v-else>
            <strong class="name">{{ w.name }}</strong>
            <span v-if="w.id === ws.current" class="chip manual">open</span>
            <span v-if="w.per_site" class="chip" title="Each Site N folder is sorted into its own output folder">per site</span>
            <span class="grow" />
            <span class="hint">last opened {{ when(w.opened) }}</span>
          </template>
        </div>
        <dl>
          <dt>Photos</dt>
          <dd><code v-for="f in folders(w)" :key="f">{{ f }}</code></dd>
          <dt>Output</dt>
          <dd v-if="moving !== w.id"><code>{{ w.out }}</code></dd>
          <dd v-else class="move">
            <form class="row" @submit.prevent="move(w)">
              <input v-model="newOut" type="text" class="grow" aria-label="Output folder" spellcheck="false" @keydown.esc="moving = null" />
              <button type="button" @click="browsingOut = !browsingOut">Browse…</button>
              <button type="submit" class="primary">Save</button>
              <button type="button" @click="moving = null">Cancel</button>
            </form>
            <span class="hint">Its labels (labels.jsonl) and event folders are there: another folder starts without them.</span>
            <FolderPicker
              v-if="browsingOut"
              :start="newOut.split('/').slice(0, -1).join('/') || undefined"
              pick-label="Put the output here"
              @pick="(l) => { newOut = l.path; browsingOut = false }"
              @cancel="browsingOut = false"
            />
          </dd>
        </dl>
        <div v-if="ws.opening?.id === w.id && ws.opening.error" class="warn">Couldn't open it: {{ ws.opening.error }}</div>
        <div class="row">
          <span class="grow" />
          <button v-if="renaming !== w.id" @click="startRename(w)">Rename</button>
          <button v-if="moving !== w.id" :disabled="!!store.ws?.job?.running" @click="startMove(w)">Change output…</button>
          <button :disabled="ws.opening?.id === w.id && busyOpening" @click="forget(w)">Forget</button>
          <RouterLink v-if="w.id === ws.current && !busyOpening" to="/"><button class="primary">Review photos</button></RouterLink>
          <button v-else class="primary" :disabled="busyOpening" @click="openWorkspace(w.id)">
            {{ ws.opening?.id === w.id && busyOpening ? 'Opening…' : 'Open' }}
          </button>
        </div>
      </li>
    </ul>
    <p v-if="ws" class="hint">Workspaces are kept in <code>{{ ws.db }}</code>.</p>
  </main>
</template>

<style scoped>
.page { max-width: 900px; margin: 0 auto; padding: 16px; display: flex; flex-direction: column; gap: 12px; }
h1 { font-size: 20px; margin: 0; }
h2 { font-size: 16px; margin: 0 0 8px; }
p { margin: 0; }
.new { display: flex; flex-direction: column; gap: 8px; }
.fields { display: grid; grid-template-columns: auto 1fr; gap: 8px 12px; align-items: center; }
.fields label { color: var(--muted); font-size: 13px; }
.path { word-break: break-all; }
.list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 10px; }
.list li { display: flex; flex-direction: column; gap: 6px; }
.list li.current { border-color: var(--accent); }
.name { font-size: 16px; }
dl { display: grid; grid-template-columns: auto 1fr; gap: 2px 12px; margin: 0; font-size: 13px; }
dt { color: var(--muted); }
dd { margin: 0; display: flex; flex-direction: column; word-break: break-all; }
dd.move { gap: 6px; word-break: normal; }
a { text-decoration: none; }
</style>
