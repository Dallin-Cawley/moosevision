// Which photos the grid shows, and the order you step through them in. Kept in the URL query,
// so a view survives a reload and the label page steps through the same list.

import { clock, clockText } from './timefmt'
import type { Photo } from './types'

/** verified: a person confirmed or set the photo's labels; unverified: the model's labels, or none yet */
export type StateFilter = '' | 'verified' | 'unverified'
/** how the grid groups photos: by event folder within each site (the default), or by site only */
export type Grouping = 'event' | 'site'

export interface Filters {
  /** site name, or '' for every site */
  site: string
  /** a label the photo has, or '' */
  label: string
  state: StateFilter
  /** only photos worth a look (see needsLook) */
  look: boolean
  /** only photos whose folders aren't up to date yet */
  pending: boolean
  /** event folder (or `unsure`), or '' */
  folder: string
  /** text in the file path */
  q: string
  group: Grouping
}

export const NO_FILTERS: Filters = { site: '', label: '', state: '', look: false, pending: false, folder: '', q: '', group: 'event' }

type Query = Record<string, unknown>

const str = (v: unknown) => (typeof v === 'string' ? v : Array.isArray(v) && typeof v[0] === 'string' ? v[0] : '')
const STATES: StateFilter[] = ['', 'verified', 'unverified']

export function fromQuery(q: Query): Filters {
  const state = str(q.state) as StateFilter
  return {
    site: str(q.site),
    label: str(q.label),
    state: STATES.includes(state) ? state : '',
    look: str(q.look) === '1',
    pending: str(q.pending) === '1',
    folder: str(q.folder),
    q: str(q.q),
    group: str(q.group) === 'site' ? 'site' : 'event',
  }
}

export function toQuery(f: Filters): Record<string, string> {
  const out: Record<string, string> = {}
  if (f.site) out.site = f.site
  if (f.label) out.label = f.label
  if (f.state) out.state = f.state
  if (f.look) out.look = '1'
  if (f.pending) out.pending = '1'
  if (f.folder) out.folder = f.folder
  if (f.q) out.q = f.q
  if (f.group === 'site') out.group = 'site'
  return out
}

const sameSet = (a: string[], b: string[]) => a.length === b.length && a.every((x) => b.includes(x))

/** A person confirmed or set the photo's labels. */
export const verified = (p: Photo): boolean => p.source === 'manual'

/** Verified with labels other than the model suggested. */
export function corrected(p: Photo): boolean {
  return verified(p) && !(p.model && sameSet(p.model.labels, p.labels))
}

/**
 * Unverified photos whose labels are likeliest to be wrong: the model was unsure, couldn't name the
 * animal, added a label from other photos rather than seeing it here, or has no result at all.
 */
export function needsLook(p: Photo): boolean {
  if (verified(p)) return false
  if (!p.model) return true
  return p.model.unsure || p.model.labels.includes('unidentified') || Object.keys(p.model.inferred).length > 0
}

/** Why a photo is worth a look, in words. */
export function lookReason(p: Photo): string {
  if (!p.model) return 'no labels yet'
  if (p.model.labels.includes('unidentified')) return "an animal was seen but couldn't be named"
  const rules = Object.entries(p.model.inferred)
  if (rules.length) {
    const how = { smoothed: 'from the neighbouring photo', carried: 'carried over from the moose photo just before', from_event: 'from the rest of its event' }
    return rules.map(([rule, labels]) => `${labels!.join(', ')} added ${how[rule as keyof typeof how]}`).join('; ')
  }
  return 'the labels are unsure'
}

export function matches(p: Photo, f: Filters): boolean {
  if (f.site && (p.site ?? '') !== f.site) return false
  if (f.label && !p.labels.includes(f.label)) return false
  if (f.state && (f.state === 'verified') !== verified(p)) return false
  if (f.look && !needsLook(p)) return false
  if (f.pending && p.applied) return false
  if (f.folder && p.folder !== f.folder) return false
  if (f.q && !p.rel.toLowerCase().includes(f.q.toLowerCase())) return false
  return true
}

export function select(photos: Photo[], f: Filters): Photo[] {
  return photos.filter((p) => matches(p, f))
}

/** The folder a photo is filed in after Apply: an event folder, `unsure`, or '' (none). */
export const UNSURE = 'unsure'

/** Where a photo goes in the grid: its site, and (grouping by event) its folder. */
export function groupKey(p: Photo, group: Grouping): string {
  return group === 'event' ? `${p.site ?? ''}\u0000${p.folder ?? ''}` : (p.site ?? '')
}

/**
 * The photos shown, in the grid's order (the label page steps through the same order). By site:
 * as the catalogue has them (site, then time). By event: within each site, the event folders in time
 * order (their names start with the time), then `unsure`, then photos in no folder; time order inside.
 */
export function arrange(photos: Photo[], f: Filters): Photo[] {
  const shown = select(photos, f)
  if (f.group !== 'event') return shown
  const siteOrder = new Map<string, number>()
  for (const p of shown) if (!siteOrder.has(p.site ?? '')) siteOrder.set(p.site ?? '', siteOrder.size)
  const rank = (p: Photo) => (!p.folder ? 2 : p.folder === UNSURE ? 1 : 0)
  // the catalogue is in time order within a site: a stable sort keeps it inside each folder
  return shown
    .map((p, i) => ({ p, i }))
    .sort(
      (a, b) =>
        siteOrder.get(a.p.site ?? '')! - siteOrder.get(b.p.site ?? '')! ||
        rank(a.p) - rank(b.p) ||
        (a.p.folder ?? '').localeCompare(b.p.folder ?? '') ||
        a.i - b.i,
    )
    .map(({ p }) => p)
}

/** An event folder's name, `2024-08-24_185702_moose-deer`, as its start and animals. */
export function eventParts(folder: string): { start: string; animals: string[] } | null {
  const m = folder.match(/^(\d{4}-\d{2}-\d{2})_(\d{2})(\d{2})(\d{2})_(.+)$/)
  return m ? { start: `${m[1]} ${m[2]}:${m[3]}:${m[4]}`, animals: m[5].split('-') } : null
}

/** How many photos each value of `key` would show, with the other filters as they are. */
export function counts(photos: Photo[], f: Filters, key: 'site' | 'label' | 'folder' | 'state'): Map<string, number> {
  const rest = { ...f, [key]: '' }
  const out = new Map<string, number>()
  for (const p of photos) {
    if (!matches(p, rest)) continue
    const values =
      key === 'label' ? p.labels : [key === 'site' ? (p.site ?? '') : key === 'state' ? (verified(p) ? 'verified' : 'unverified') : (p.folder ?? '')]
    for (const v of values) if (v) out.set(v, (out.get(v) ?? 0) + 1)
  }
  return out
}

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December']

/** A folder for people: `2024-08-24_185702_dog-wild_canid-deer` → "Aug 24, 18:57 — dog, wild canid, deer"
 * (12-hour: "Aug 24, 6:57 PM — …"). */
export function folderLabel(folder: string, h24 = clock.h24): string {
  if (folder === UNSURE) return 'Unsure (an animal, not named)'
  const e = eventParts(folder)
  if (!e) return folder
  const month = MONTHS[Number(e.start.slice(5, 7)) - 1]?.slice(0, 3) ?? e.start.slice(5, 7)
  const animals = e.animals.map((a) => a.replace(/_/g, ' ')).join(', ')
  return `${month} ${Number(e.start.slice(8, 10))}, ${clockText(e.start.slice(11, 16), false, h24)} — ${animals}`
}

/**
 * The folder filter's choices, readable and in time order, grouped by month ("August 2024"):
 * `unsure` first (in a group of its own, '').
 */
export function folderGroups(options: [string, number][], h24 = clock.h24): { month: string; options: { value: string; label: string; n: number }[] }[] {
  const out: { month: string; options: { value: string; label: string; n: number }[] }[] = []
  const sorted = [...options].sort((a, b) => (a[0] === UNSURE ? -1 : b[0] === UNSURE ? 1 : a[0].localeCompare(b[0])))
  for (const [value, n] of sorted) {
    const e = eventParts(value)
    const month = e ? `${MONTHS[Number(e.start.slice(5, 7)) - 1]} ${e.start.slice(0, 4)}` : ''
    if (out.at(-1)?.month !== month || !out.length) out.push({ month, options: [] })
    out.at(-1)!.options.push({ value, label: folderLabel(value, h24), n })
  }
  return out
}