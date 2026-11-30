<script setup lang="ts">
// Browse the backend machine's folders and pick one. The backend lists folder names only.
import { onMounted, ref } from 'vue'
import { api } from '../api'
import type { FolderListing } from '../types'

const props = defineProps<{ start?: string; pickLabel?: string }>()
const emit = defineEmits<{ pick: [listing: FolderListing]; cancel: [] }>()

const listing = ref<FolderListing | null>(null)
const typed = ref('')
const error = ref('')
const busy = ref(false)

async function go(path?: string) {
  busy.value = true
  try {
    listing.value = await api.folder(path)
    typed.value = listing.value.path
    error.value = ''
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    busy.value = false
  }
}

const join = (dir: string, name: string) => (dir.endsWith('/') ? dir + name : `${dir}/${name}`)
// "/home/me/Documents" -> ["/", "/home", "/home/me", "/home/me/Documents"], for the breadcrumbs
const crumbs = (path: string) => {
  const parts = path.split('/').filter(Boolean)
  return [{ name: '/', path: '/' }, ...parts.map((name, i) => ({ name, path: '/' + parts.slice(0, i + 1).join('/') }))]
}

onMounted(() => go(props.start || undefined).then(() => (!listing.value && props.start ? go() : undefined)))
</script>

<template>
  <div class="picker card">
    <form class="row" @submit.prevent="go(typed)">
      <input v-model="typed" type="text" class="grow" aria-label="Folder path" spellcheck="false" />
      <button type="submit" :disabled="busy">Go</button>
    </form>
    <p v-if="error" class="warn">{{ error }}</p>
    <template v-if="listing">
      <nav class="crumbs">
        <template v-for="(c, i) in crumbs(listing.path)" :key="c.path">
          <span v-if="i > 1" class="hint">/</span>
          <button class="link" :disabled="busy" @click="go(c.path)">{{ c.name }}</button>
        </template>
      </nav>
      <ul class="dirs">
        <li v-if="listing.parent">
          <button class="link" :disabled="busy" @click="go(listing.parent)">↑ up</button>
        </li>
        <li v-for="d in listing.dirs" :key="d">
          <button class="link" :disabled="busy" @click="go(join(listing.path, d))">📁 {{ d }}</button>
        </li>
        <li v-if="!listing.dirs.length" class="hint">No folders in here.</li>
      </ul>
      <div class="row">
        <span class="hint grow">
          {{ listing.images ? `${listing.images} photo(s) directly in this folder` : 'No photos directly in this folder (subfolders count too)' }}
        </span>
        <button @click="emit('cancel')">Cancel</button>
        <button class="primary" :disabled="busy" @click="emit('pick', listing)">{{ pickLabel ?? 'Use this folder' }}</button>
      </div>
    </template>
  </div>
</template>

<style scoped>
.picker { display: flex; flex-direction: column; gap: 8px; }
.crumbs { display: flex; flex-wrap: wrap; align-items: center; gap: 2px; font-size: 13px; }
.dirs { list-style: none; margin: 0; padding: 4px; max-height: 300px; overflow: auto; border: 1px solid var(--line); border-radius: 6px; }
.dirs li { padding: 1px 0; }
button.link { border: 0; background: none; padding: 2px 6px; text-align: left; border-radius: 4px; }
button.link:hover:not(:disabled) { background: var(--raised); }
.dirs button.link { width: 100%; }
p { margin: 0; }
</style>
