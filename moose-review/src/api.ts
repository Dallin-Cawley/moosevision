import type { ApplyResult, Catalog, Changes, ExportResult, FolderListing, Meta, Photo, Workspace, WorkspaceStatus } from './types'

/** An error from the backend, with its HTTP status (0: couldn't reach it). */
export class ApiError extends Error {
  constructor(
    message: string,
    public status: number,
  ) {
    super(message)
  }
}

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
    throw new ApiError("can't reach moosevision serve", 0)
  }
  const data = await r.json().catch(() => ({}))
  if (!r.ok) throw new ApiError((data as { error?: string }).error || `${r.status} ${r.statusText}`, r.status)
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

  workspaces: () => call<WorkspaceStatus>('GET', '/api/workspaces'),
  /** `out` and `name` default to "<photos>-sorted" next to the photos, and the folder's name */
  addWorkspace: (photos: string, out?: string, name?: string) =>
    call<{ workspace: Workspace; status: WorkspaceStatus }>('POST', '/api/workspaces', { photos, out, name }),
  openWorkspace: (id: number) => call<WorkspaceStatus>('POST', `/api/workspaces/${id}/open`),
  renameWorkspace: (id: number, name: string) => call<WorkspaceStatus>('PUT', `/api/workspaces/${id}`, { name }),
  /** another output folder (checked: it must be writable); an open workspace is opened again */
  setWorkspaceOutput: (id: number, out: string) => call<WorkspaceStatus>('PUT', `/api/workspaces/${id}`, { out }),
  forgetWorkspace: (id: number) => call<WorkspaceStatus>('DELETE', `/api/workspaces/${id}`),
  /** run moosevision on the open workspace (in the background; see `job` in the status) */
  sort: () => call<WorkspaceStatus>('POST', '/api/sort'),
  stopSort: () => call<WorkspaceStatus>('POST', '/api/sort/stop'),
  /** the folders in a folder (home when no path) */
  folder: (path?: string) => call<FolderListing>('GET', `/api/fs${path ? `?path=${encodeURIComponent(path)}` : ''}`),
}
