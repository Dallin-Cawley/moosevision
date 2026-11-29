<script setup lang="ts">
// Label buttons (keys 1-9, 0 for the first ten) and adding or removing labels of your own.
import { computed, ref } from 'vue'
import { keyFor, toggle } from '../labels'
import { addLabel, removeLabel, store, unusedCustom } from '../store'

const props = defineProps<{ modelValue: string[]; showKeys?: boolean }>()
const emit = defineEmits<{ 'update:modelValue': [string[]] }>()

const vocab = computed(() => store.meta?.vocab ?? [])
const exclusive = computed(() => store.meta?.exclusive ?? [])
const removable = computed(() => unusedCustom())
const newLabel = ref('')

function pick(name: string) {
  emit('update:modelValue', toggle(props.modelValue, name, vocab.value, exclusive.value))
}

async function add() {
  const name = newLabel.value.trim()
  if (!name) return
  const label = await addLabel(name)
  if (label) {
    newLabel.value = ''
    if (!props.modelValue.includes(label)) pick(label) // you probably added it for this photo
  }
}

defineExpose({ pick })
</script>

<template>
  <div class="labels">
    <span v-for="(name, i) in vocab" :key="name" class="item">
      <button type="button" :class="{ on: modelValue.includes(name), excl: exclusive.includes(name) }" @click="pick(name)">
        <span>{{ name }}</span><kbd v-if="showKeys && keyFor(i)">{{ keyFor(i) }}</kbd>
      </button>
      <button v-if="removable.has(name)" type="button" class="x" :title="`Remove the label ${name}`" @click="removeLabel(name)">×</button>
    </span>
  </div>
  <form class="add" autocomplete="off" @submit.prevent="add">
    <input v-model="newLabel" type="text" maxlength="40" placeholder="new label, e.g. bobcat" aria-label="New label" @keydown.stop />
    <button type="submit" :disabled="!newLabel.trim()">Add</button>
  </form>
</template>

<style scoped>
.labels { display: grid; grid-template-columns: repeat(auto-fill, minmax(130px, 1fr)); gap: 6px; }
.item { display: flex; gap: 4px; }
.item > button:first-child { flex: 1; display: flex; justify-content: space-between; align-items: center; gap: 6px; text-align: left; }
.excl:not(.on) { border-style: dashed; }
.x { padding: 6px 8px; color: var(--muted); }
.add { display: flex; gap: 6px; margin-top: 8px; }
.add input { flex: 1; min-width: 0; }
</style>
