// What `moosevision serve` sends. See moosevision-rs/src/serve.rs.

export interface Box {
  label: string
  conf: number
  /** x0, y0, x1, y1 as fractions of the photo above the camera's info bar */
  box: [number, number, number, number]
  /** the box's top species and score, e.g. "moose 0.81" */
  top: string | null
}

/** What moosevision alone decided. Shown for reference; the photo's `labels` are what counts. */
export interface ModelView {
  labels: string[]
  unsure: boolean
  /** labels a rule added from other photos rather than seeing them here */
  inferred: Partial<Record<'smoothed' | 'carried' | 'from_event', string[]>>
  boxes: Box[]
}

export type Source = 'manual' | 'moosevision' | 'none'

export interface Photo {
  id: number
  rel: string
  site: string | null
  /** start of the photo's SHA-256, so its picture URLs change with its content */
  v: string
  taken: string | null
  /** the labels: a person's if given, else moosevision's */
  labels: string[]
  source: Source
  model: ModelView | null
  /** the event folder the photo goes in (after Apply) */
  event: string | null
  /** event folder, `unsure`, or null (no animal, or no capture time) */
  folder: string | null
  /** the folders already reflect this photo's labels */
  applied: boolean
  /** has a capture time, so it can take part in events */
  sortable: boolean
}

export interface Meta {
  vocab: string[]
  custom: string[]
  exclusive: string[]
  info_bar: number
  animal_threshold: number
  total: number
  manual: number
  pending: number
  out: string
  sites: (string | null)[]
}

export interface Catalog {
  meta: Meta
  photos: Photo[]
}

/** Photos whose labels, event or state changed, and the new totals. */
export interface Changes {
  photos: Photo[]
  meta: Meta
}

export interface ApplyResult extends Changes {
  code: number
  summaries: string[]
  skipped: number
}

export interface ExportReport {
  folder: string
  tagged: number
  plain: string[]
  zip: string | null
}

export interface ExportResult {
  exports: ExportReport[]
  applied: ApplyResult | null
  meta: Meta
}
