// The catalogue, shared by every page, and the actions that change it.

import { reactive } from 'vue'
import { api, ApiError } from './api'
import type { ApplyResult, Changes, ExportResult, Meta, Photo, Workspace, WorkspaceStatus } from './types'

export const store = reactive({
  meta: null as Meta | null,
  photos: [] as Photo[],
  loadError: '',
  /** the backend has no workspace open */
  noWorkspace: false,
  /** the workspaces, the open one, and the one being opened */
  ws: null as WorkspaceStatus | null,
  /** what's running: '', 'apply' or 'export' */
  busy: '',
  /** the latest notice, with `error` for failures */
  notice: null as { text: string; error?: boolean; detail?: string[] } | null,
})

let loading: Promise<void> | null = null

export function load(force = false): Promise<void> {
  if (!loading || force) {
    loading = api
      .catalog()
      .then((c) => {
        store.meta = c.meta
        store.photos = c.photos
        store.loadError = ''
        store.noWorkspace = false
      })
      .catch((e: Error) => {
        store.meta = null
        store.photos = []
        // 409: nothing is open yet, which isn't a failure
        store.noWorkspace = e instanceof ApiError && e.status === 409
        store.loadError = store.noWorkspace ? '' : e.message
        loading = null
      })
  }
  return loading
}

function merge(ch: Changes) {
  for (const p of ch.photos) store.photos[p.id] = p
  store.meta = ch.meta
}

export function notify(text: string, error = false, detail?: string[]) {
  store.notice = { text, error, detail }
}

/** Verify photos with these labels (`null`: unverify, back to the model's). Returns false if it failed (and says why). */
export async function setLabels(ids: number[], labels: string[] | null): Promise<boolean> {
  if (!ids.length) return true
  try {
    merge(await api.setLabels(ids, labels))
    return true
  } catch (e) {
    notify(`Not saved: ${(e as Error).message}`, true)
    return false
  }
}

export async function addLabel(name: string): Promise<string | null> {
  try {
    const r = await api.addLabel(name)
    store.meta = r.meta
    return r.label
  } catch (e) {
    notify(`Label not added: ${(e as Error).message}`, true)
    return null
  }
}

export async function removeLabel(name: string): Promise<void> {
  try {
    store.meta = (await api.removeLabel(name)).meta
  } catch (e) {
    notify(`Label not removed: ${(e as Error).message}`, true)
  }
}

function applied(r: ApplyResult): string[] {
  const out = [...r.summaries]
  if (r.skipped) out.push(`${r.skipped} photo(s) without any labels were left as they were: run moosevision sort on them first.`)
  return out
}

export async function applyToFolders(): Promise<void> {
  if (store.busy) return
  store.busy = 'apply'
  try {
    const r = await api.apply()
    merge(r)
    notify(r.code ? 'Folders updated, with problems: see below' : 'Event folders, events.csv and results.jsonl are up to date.', r.code !== 0, applied(r))
  } catch (e) {
    notify(`Folders not updated: ${(e as Error).message}`, true)
  } finally {
    store.busy = ''
  }
}

export async function exportAll(zip: boolean): Promise<void> {
  if (store.busy) return
  store.busy = 'export'
  try {
    const r: ExportResult = await api.exportAll(zip)
    if (r.applied) merge(r.applied)
    store.meta = r.meta
    const tagged = r.exports.reduce((n, e) => n + e.tagged, 0)
    const detail = r.exports.flatMap((e) => [
      `${e.folder}: ${e.tagged} photo(s) tagged${e.zip ? `, zipped to ${e.zip}` : ''}`,
      ...e.plain.map((p) => `  copied without keywords: ${p}`),
    ])
    notify(`Exported ${tagged} photo(s) with their labels as XMP keywords.`, false, detail)
  } catch (e) {
    notify(`Not exported: ${(e as Error).message}`, true)
  } finally {
    store.busy = ''
  }
}

/** Custom labels no photo uses yet: only those can be removed. */
export function unusedCustom(): Set<string> {
  const used = new Set(store.photos.filter((p) => p.source === 'manual').flatMap((p) => p.labels)) // verified photos
  return new Set((store.meta?.custom ?? []).filter((c) => !used.has(c)))
}

// ------------------------------------------------------------ workspaces

export function currentWorkspace(): Workspace | null {
  const ws = store.ws
  return ws?.workspaces.find((w) => w.id === ws.current) ?? null
}

export function openingWorkspace(): Workspace | null {
  const ws = store.ws
  return ws?.workspaces.find((w) => w.id === ws.opening?.id) ?? null
}

let following = false

/** Called when another workspace becomes the open one (its photos are in the store by then). */
let onSwitch: () => void = () => {}
export function whenSwitched(f: () => void) {
  onSwitch = f
}

const opening = (ws: WorkspaceStatus | null) => !!ws?.opening && !ws.opening.error
const sorting = (ws: WorkspaceStatus | null) => !!ws?.job?.running

/** Keep `store.ws` up to date while a workspace opens or moosevision sorts; load the photos again
 * when a workspace (re)opens, and say how a sort ended. */
async function follow() {
  if (following) return
  following = true
  try {
    while (opening(store.ws) || sorting(store.ws)) {
      await new Promise((r) => setTimeout(r, 500))
      const before = store.ws!
      store.ws = await api.workspaces()
      if (sorting(before) && !sorting(store.ws)) sortEnded()
      // a workspace finished opening (after a sort it's reopened, maybe between two looks)
      const opened = (opening(before) || sorting(before)) && !opening(store.ws) && !sorting(store.ws)
      if (opened && !store.ws.opening && store.ws.current !== null) {
        await load(true)
        onSwitch()
      }
    }
    const err = store.ws?.opening?.error
    if (err) notify(`Couldn't open ${openingWorkspace()?.name ?? 'the workspace'}: ${err}`, true)
  } catch (e) {
    notify(`Lost track of the backend: ${(e as Error).message}`, true)
  } finally {
    following = false
  }
}

function sortEnded() {
  const j = store.ws?.job
  if (!j) return
  const notes = j.notes.length ? ['', ...j.notes] : []
  if (j.stopped) notify('Sorting stopped. The photos labelled so far are kept; the folders weren\'t changed.', false, notes)
  else if (j.error) notify(`Sorting failed: ${j.error}`, true, notes)
  else if (j.report)
    notify(j.report.code ? 'Sorted, with problems: see below' : 'Sorted: moosevision labelled the photos and filed them in event folders.', j.report.code !== 0, [
      ...j.report.summaries,
      ...notes,
    ])
}

/** Run moosevision on the open workspace: the models label photos without a result yet. */
export async function startSort(): Promise<void> {
  try {
    store.ws = await api.sort()
    void follow()
  } catch (e) {
    notify(`Not started: ${(e as Error).message}`, true)
  }
}

export async function stopSort(): Promise<void> {
  try {
    store.ws = await api.stopSort()
  } catch (e) {
    notify(`Not stopped: ${(e as Error).message}`, true)
  }
}

/** Fetch the workspaces; follow one that's being opened. */
export async function loadWorkspaces(): Promise<WorkspaceStatus | null> {
  try {
    store.ws = await api.workspaces()
    if (opening(store.ws) || sorting(store.ws)) void follow()
    return store.ws
  } catch (e) {
    store.loadError = (e as Error).message
    return null
  }
}

export async function openWorkspace(id: number): Promise<void> {
  try {
    store.ws = await api.openWorkspace(id)
    void follow()
  } catch (e) {
    notify(`Not opened: ${(e as Error).message}`, true)
  }
}

/** Make a workspace for a photos folder and open it. Returns false if it failed (and says why). */
export async function addWorkspace(photos: string, out?: string, name?: string): Promise<boolean> {
  try {
    const r = await api.addWorkspace(photos, out || undefined, name || undefined)
    store.ws = r.status
    await openWorkspace(r.workspace.id)
    return true
  } catch (e) {
    notify(`Workspace not made: ${(e as Error).message}`, true)
    return false
  }
}

export async function renameWorkspace(id: number, name: string): Promise<void> {
  try {
    store.ws = await api.renameWorkspace(id, name)
  } catch (e) {
    notify(`Not renamed: ${(e as Error).message}`, true)
  }
}

/** Point a workspace at another output folder. Returns false if it failed (and says why). */
export async function setWorkspaceOutput(id: number, out: string): Promise<boolean> {
  try {
    store.ws = await api.setWorkspaceOutput(id, out)
    void follow() // an open workspace is opened again
    return true
  } catch (e) {
    notify(`Output folder not changed: ${(e as Error).message}`, true)
    return false
  }
}

export async function forgetWorkspace(id: number): Promise<void> {
  const wasOpen = store.ws?.current === id
  try {
    store.ws = await api.forgetWorkspace(id)
    if (wasOpen) await load(true)
  } catch (e) {
    notify(`Not removed: ${(e as Error).message}`, true)
  }
}
