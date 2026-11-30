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

/** A photos folder and the output folder it's sorted into. Kept in the backend's database. */
export interface Workspace {
  id: number
  name: string
  /** photo folders, separated by ';' */
  photos: string
  out: string
  /** several "Site N" folders, each sorted into <out>/Site N */
  per_site: boolean
  labels: string | null
  created: string
  /** when it was last opened, or null if never */
  opened: string | null
}

/** How far opening a workspace has got. */
export interface Opening {
  id: number
  phase: string
  done: number
  total: number
  /** why it failed, if it did */
  error: string | null
}

/** moosevision sorting a workspace: running the models where needed, then placing the photos. */
export interface Job {
  workspace: number
  started: string
  running: boolean
  phase: string
  done: number
  total: number
  /** seconds spent in this phase */
  secs: number
  /** asked to stop, not stopped yet */
  stopping: boolean
  /** problems along the way (photos that couldn't be read, …) */
  notes: string[]
  /** how it went, when it ended without failing */
  report?: { code: number; summaries: string[]; skipped: number }
  /** why it failed or stopped */
  error?: string
  stopped?: boolean
}

export interface WorkspaceStatus {
  workspaces: Workspace[]
  /** the open workspace's id */
  current: number | null
  opening: Opening | null
  /** the latest sort: running, or how it ended */
  job: Job | null
  /** where a run puts the models, e.g. "GPU: GPU via OpenVINO" (a run says if it falls back to the CPU) */
  engine: { description: string; gpu: boolean }
  home: string | null
  db: string
}

export interface FolderListing {
  path: string
  parent: string | null
  dirs: string[]
  /** photos directly in this folder (not in its subfolders) */
  images: number
  /** where a workspace for this folder puts its output unless told otherwise */
  default_out: string
}
