<script setup lang="ts">
import { watch } from 'vue'
import { store } from '../store'

let timer: ReturnType<typeof setTimeout> | undefined
// short successes go away by themselves; errors and reports with details stay until closed
watch(
  () => store.notice,
  (n) => {
    clearTimeout(timer)
    if (n && !n.error && !n.detail?.length) timer = setTimeout(() => (store.notice = null), 4000)
  },
)
</script>

<template>
  <div v-if="store.notice" class="notice" :class="{ error: store.notice.error }" role="status">
    <div class="row">
      <strong class="grow">{{ store.notice.text }}</strong>
      <button class="close" aria-label="Close" @click="store.notice = null">×</button>
    </div>
    <ul v-if="store.notice.detail?.length">
      <li v-for="(d, i) in store.notice.detail" :key="i"><code>{{ d }}</code></li>
    </ul>
  </div>
</template>

<style scoped>
.notice { margin: 10px 16px 0; padding: 10px 12px; border: 1px solid var(--accent); border-radius: 8px; background: var(--card); }
.notice.error { border-color: var(--warn); background: var(--warn-bg); }
.close { padding: 0 8px; border: 0; background: none; font-size: 18px; }
ul { margin: 6px 0 0; padding-left: 18px; max-height: 30vh; overflow: auto; }
li code { white-space: pre-wrap; word-break: break-all; }
</style>
