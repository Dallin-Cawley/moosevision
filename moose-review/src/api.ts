import type { ApplyResult, Catalog, Changes, ExportResult, Meta, Photo } from './types'

async function call<T>(method: string, url: string, body?: unknown): Promise<T> {
  const init: RequestInit = { method }
  if (body !== undefined) {
    init.headers = { 'Content-Type': 'application/json' }
    init.body = JSON.stringify(body)
  }
  let r: Response
  try {
    r = await fetch(url, init)
  } catch {
    throw new Error("can't reach moosevision serve")
  }
  const data = await r.json().catch(() => ({}))
  if (!r.ok) throw new Error((data as { error?: string }).error || `${r.status} ${r.statusText}`)
  return data as T
}

export const thumbUrl = (p: Photo) => `/api/photos/${p.id}/thumb?v=${p.v}`
export const imageUrl = (p: Photo) => `/api/photos/${p.id}/image?v=${p.v}`

export const api = {
  catalog: () => call<Catalog>('GET', '/api/catalog'),
  /** `null` drops the manual labels: the photo goes back to moosevision's */
  setLabels: (ids: number[], labels: string[] | null) =>
    ids.length === 1
      ? call<Changes>('PUT', `/api/photos/${ids[0]}/labels`, { labels })
      : call<Changes>('PUT', '/api/labels', { ids, labels }),
  addLabel: (name: string) => call<{ label: string; meta: Meta }>('POST', '/api/vocab', { name }),
  removeLabel: (name: string) => call<{ meta: Meta }>('DELETE', `/api/vocab/${encodeURIComponent(name)}`),
  apply: () => call<ApplyResult>('POST', '/api/apply'),
  exportAll: (zip: boolean) => call<ExportResult>('POST', '/api/export', { zip }),
}
