// The catalogue, shared by every page, and the actions that change it.

import { reactive } from 'vue'
import { api } from './api'
import type { ApplyResult, Changes, ExportResult, Meta, Photo } from './types'

export const store = reactive({
  meta: null as Meta | null,
  photos: [] as Photo[],
  loadError: '',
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
      })
      .catch((e: Error) => {
        store.loadError = e.message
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

/** Set a person's labels (`null`: back to moosevision's). Returns false if it failed (and says why). */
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
  const used = new Set(store.photos.filter((p) => p.source === 'manual').flatMap((p) => p.labels))
  return new Set((store.meta?.custom ?? []).filter((c) => !used.has(c)))
}
