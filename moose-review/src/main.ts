import { createApp } from 'vue'
import { createRouter, createWebHistory } from 'vue-router'
import App from './App.vue'
import PreviewView from './views/PreviewView.vue'
import LabelView from './views/LabelView.vue'
import WorkspacesView from './views/WorkspacesView.vue'
import './style.css'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/', name: 'preview', component: PreviewView },
    { path: '/workspaces', name: 'workspaces', component: WorkspacesView },
    { path: '/photo/:id(\\d+)', name: 'photo', component: LabelView, props: (r) => ({ id: Number(r.params.id) }) },
    { path: '/:rest(.*)*', redirect: '/' },
  ],
})

createApp(App).use(router).mount('#app')
