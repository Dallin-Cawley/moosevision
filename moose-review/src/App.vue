<script setup lang="ts">
import { onMounted } from 'vue'
import AppHeader from './components/AppHeader.vue'
import Notice from './components/Notice.vue'
import { load, store } from './store'

onMounted(() => load())
</script>

<template>
  <AppHeader />
  <Notice />
  <main v-if="store.loadError" class="empty">
    <p>Couldn't load the photos: {{ store.loadError }}.</p>
    <p class="hint">Is <code>moosevision serve</code> running?</p>
    <button @click="load(true)">Try again</button>
  </main>
  <main v-else-if="!store.meta" class="empty"><p class="hint">Loading photos…</p></main>
  <RouterView v-else />
</template>
