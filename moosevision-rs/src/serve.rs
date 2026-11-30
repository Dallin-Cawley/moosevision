//! `moosevision serve`: the API behind moose-review, the browser app for checking and correcting labels.
//!
//! There is one source of labels: the label store (`labels.jsonl`), keyed by each photo's SHA-256.
//! moosevision's own labels are the starting point; a label a person gives (`"manual"`) replaces them
//! and no rule changes it. Labelling only writes the store. `POST /api/apply` re-sorts the event
//! folders from the store (never running the models), and `POST /api/export` makes tagged copies.
//!
//! Photos are addressed by their number in the catalogue, never by a path from the request.
//!
//! The app works in one **workspace** at a time: a photos folder and the output folder it's sorted
//! into, kept in the review app's SQLite database (see `db.rs`) with what's known about each photo
//! file. Opening a workspace runs in the background; `GET /api/workspaces` reports how far it got.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use chrono::NaiveDateTime;
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::camtz::CameraTz;
use crate::config::SortArgs;
use crate::db::{Db, FileFacts, Workspace};
use crate::exiftime::{capture_time, capture_time_bytes};
use crate::labeler::{fingerprint, model_name};
use crate::models::Manifest;
use crate::rules::{NO_ANIMAL, PhotoLabels, UNIDENTIFIED, UNSURE_DIR};
use crate::sort::{RunOpts, STOPPED, Tracker, by_site, decide, export_site, find_images, parallel_map, run_with, site_dirs};
use crate::store::{LabelStore, file_key, resolved, sha256_hex};

/// The label choices every catalogue starts with; keys 1-9 and 0 pick them in this order.
pub const DEFAULT_LABELS: [&str; 10] = ["moose", "deer", "elk", "human", "dog", "wild_canid", "cougar", "turkey", UNIDENTIFIED, NO_ANIMAL];
const EXCLUSIVE: [&str; 2] = [UNIDENTIFIED, NO_ANIMAL];
const THUMB_SIDE: u32 = 480;

#[derive(Args, Debug, Clone)]
pub struct ServeArgs {
    /// Address to listen on. Use 0.0.0.0:8080 only inside a container.
    #[arg(long, env = "MOOSEVISION_LISTEN", default_value = "127.0.0.1:8080")]
    pub listen: String,

    /// Also serve the built moose-review app (its `dist/` folder) from this folder.
    #[arg(long, env = "MOOSEVISION_WEB")]
    pub web: Option<PathBuf>,

    /// The review app's database: its workspaces, and what's known about each photo file
    /// (default: ~/.local/share/moosevision/moosevision.db).
    #[arg(long, env = "MOOSEVISION_DB")]
    pub db: Option<PathBuf>,

    /// Where the photos are: the app's folder browser starts here, and a new workspace inside it puts
    /// its output in the same place under the output folder (`-o`). It makes no workspace: those are
    /// picked in the app. In the environment, separate several with `;`.
    #[arg(long, env = "MOOSEVISION_PHOTOS_ROOT", value_delimiter = ';')]
    pub photos_root: Vec<PathBuf>,

    #[command(flatten)]
    pub sort: SortArgs,
}

struct Photo {
    path: PathBuf,
    /// resolved, as in links.json and the store
    resolved: PathBuf,
    rel: String,
    site: usize,
    taken: Option<NaiveDateTime>,
    key: (String, u64, i128),
    sha: String,
}

/// What the last sort wrote for a photo (`results.jsonl`).
#[derive(PartialEq)]
struct Applied {
    labels: Vec<String>,
    event: Option<String>,
}

struct Site {
    name: Option<String>,
    out: PathBuf,
    labels_path: PathBuf,
    ids: Vec<usize>,
    store: LabelStore,
    results: HashMap<PathBuf, Applied>,
}

struct Inner {
    sites: Vec<Site>,
    custom: Vec<String>,
    photos: Vec<Value>,
    cache: Option<Arc<String>>,
}

pub struct App {
    args: SortArgs,
    model: String,
    fingerprint: String,
    tz: CameraTz,
    photos: Vec<Photo>,
    vocab_path: PathBuf,
    thumbs: PathBuf,
    thumb_slots: Semaphore,
    inner: Mutex<Inner>,
    /// moosevision is sorting these photos: it writes the label stores, so nothing else may
    sorting: AtomicBool,
}

// ---------------------------------------------------------------- loading

fn rel_name(path: &FsPath, inputs: &[PathBuf]) -> String {
    for input in inputs {
        if let Ok(r) = path.strip_prefix(input) {
            let r = r.to_string_lossy().replace('\\', "/");
            if r.is_empty() {
                return path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            }
            return if inputs.len() > 1 { format!("{}/{r}", input.file_name().unwrap_or_default().to_string_lossy()) } else { r };
        }
    }
    path.to_string_lossy().into_owned()
}

fn read_results(out: &FsPath) -> HashMap<PathBuf, Applied> {
    let Ok(text) = std::fs::read_to_string(out.join("results.jsonl")) else { return HashMap::new() };
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|r| {
            let path = r.get("path")?.as_str()?;
            let labels = r.get("labels")?.as_array()?.iter().filter_map(Value::as_str).map(String::from).collect();
            let event = r.get("event_folder").and_then(Value::as_str).map(String::from);
            Some((resolved(FsPath::new(path)), Applied { labels, event }))
        })
        .collect()
}

fn read_vocab(path: &FsPath) -> Result<Vec<String>> {
    if !path.exists() {
        return Ok(vec![]);
    }
    let v: Vec<String> = serde_json::from_str(&std::fs::read_to_string(path)?).with_context(|| format!("{}: expected a JSON list of labels", path.display()))?;
    Ok(v)
}

fn write_atomic(path: &FsPath, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

impl App {
    /// Read a workspace's photos and label stores. With `db`, what's known about each photo file
    /// (its hash and capture time) comes from there, and only new or changed files are read.
    pub fn load(args: SortArgs, db: Option<&std::sync::Mutex<Db>>, progress: &Tracker) -> Result<App> {
        let tz = CameraTz::parse(&args.camera_tz)?;
        let manifest = Manifest::load(&args.engine.models)?;
        let (model, fp) = (model_name(&manifest), fingerprint(&manifest, &args.label));
        progress.start("finding photos", 0);
        let images = find_images(&args.inputs, &args.out);
        if images.is_empty() {
            bail!("no images found in {:?}", args.inputs);
        }
        let groups = by_site(images);
        if groups.len() > 1 && !args.per_site {
            bail!("the photos span {} camera sites: set --per-site (MOOSEVISION_PER_SITE=true), as for sorting", groups.len());
        }
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let mut cache = match db {
            Some(db) => db.lock().unwrap_or_else(|e| e.into_inner()).files_under(&args.inputs)?,
            None => HashMap::new(),
        };
        let n_sites = groups.len();
        let mut photos: Vec<Photo> = Vec::new();
        let mut sites: Vec<Site> = Vec::new();
        for (n, (site_no, paths)) in groups.into_iter().enumerate() {
            let of = |what: &str| match (n_sites, site_no) {
                (1, _) => what.to_string(),
                (_, Some(s)) => format!("{what}: Site {s} ({} of {n_sites})", n + 1),
                (_, None) => format!("{what}: photos outside a site folder ({} of {n_sites})", n + 1),
            };
            let (out, labels) = site_dirs(&args, site_no);
            let labels_path = labels.unwrap_or_else(|| out.join("labels.jsonl"));
            let mut store = LabelStore::open(labels_path.clone(), model.clone(), fp.clone(), tz)?;
            progress.start(of("checking photos"), paths.len());
            let keys: Vec<Option<(String, u64, i128)>> = parallel_map(&paths, threads, |p| {
                let k = file_key(p).ok();
                progress.tick();
                k
            });
            // what's known already, for files that haven't changed since
            let mut facts: Vec<Option<FileFacts>> =
                keys.iter().map(|k| k.as_ref().and_then(|k| cache.remove(&k.0).filter(|f| f.size == k.1 && f.mtime_ns == k.2))).collect();
            let new: Vec<usize> = (0..paths.len()).filter(|&i| keys[i].is_some() && facts[i].is_none()).collect();
            if !new.is_empty() {
                eprintln!("{}", of(&format!("reading {} photo(s) not seen before", new.len())));
                progress.start(of("reading new photos"), new.len());
            }
            let read: Vec<Option<FileFacts>> = parallel_map(&new, threads, |&i| {
                let k = keys[i].as_ref().expect("only photos with a key");
                // the store may know the content already: then only the capture time is read
                let f = match store.known_sha(k) {
                    Some(sha) => Some(FileFacts { size: k.1, mtime_ns: k.2, sha: sha.clone(), taken: capture_time(&paths[i]) }),
                    None => std::fs::read(&paths[i]).ok().map(|b| FileFacts { size: k.1, mtime_ns: k.2, sha: sha256_hex(&b), taken: capture_time_bytes(&b) }),
                };
                progress.tick();
                f
            });
            for (&i, f) in new.iter().zip(read) {
                facts[i] = f;
            }
            if let Some(db) = db
                && !new.is_empty()
            {
                let rows = new.iter().filter_map(|&i| Some((keys[i].as_ref()?.0.as_str(), facts[i].as_ref()?)));
                if let Err(e) = db.lock().unwrap_or_else(|e| e.into_inner()).save_files(rows) {
                    eprintln!("warning: can't remember what was read: {e:#}");
                }
            }
            let site = sites.len();
            let mut ids = Vec::new();
            for ((path, key), f) in paths.into_iter().zip(keys).zip(facts) {
                let (Some(key), Some(f)) = (key, f) else {
                    eprintln!("warning: can't read {}, left out", path.display());
                    continue;
                };
                if store.known_sha(&key).is_none() {
                    store.remember(key.clone(), f.sha.clone());
                }
                ids.push(photos.len());
                photos.push(Photo { rel: rel_name(&path, &args.inputs), resolved: resolved(&path), path, site, taken: f.taken, key, sha: f.sha });
            }
            let results = read_results(&out);
            sites.push(Site { name: site_no.map(|n| format!("Site {n}")), out, labels_path, ids, store, results });
        }
        // grid order: site, then time (photos without a capture time last), then name
        let mut order: Vec<usize> = (0..photos.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&photos[a], &photos[b]);
            (x.site, x.taken.is_none(), x.taken, &x.rel).cmp(&(y.site, y.taken.is_none(), y.taken, &y.rel))
        });
        let mut remap = vec![0; photos.len()];
        for (new, &old) in order.iter().enumerate() {
            remap[old] = new;
        }
        let mut slots: Vec<Option<Photo>> = photos.into_iter().map(Some).collect();
        let photos: Vec<Photo> = order.iter().map(|&i| slots[i].take().expect("each photo once")).collect();
        for s in &mut sites {
            s.ids = s.ids.iter().map(|&i| remap[i]).collect();
            s.ids.sort_unstable();
        }

        progress.start("working out labels and events", 0);
        let vocab_path = args.out.join("labels.vocab.json");
        let custom = read_vocab(&vocab_path)?;
        let thumbs = args.out.join(".moose-review").join("thumbs");
        let app = App {
            args,
            model,
            fingerprint: fp,
            tz,
            photos,
            vocab_path,
            thumbs,
            thumb_slots: Semaphore::new(threads.max(2)),
            inner: Mutex::new(Inner { sites, custom, photos: vec![], cache: None }),
            sorting: AtomicBool::new(false),
        };
        {
            let mut g = app.inner.try_lock().expect("not shared yet");
            app.refresh(&mut g);
        }
        Ok(app)
    }

    /// Re-read every site's store and results after a sort wrote them.
    fn reload(&self, g: &mut Inner) -> Result<()> {
        for s in &mut g.sites {
            let mut store = LabelStore::open(s.labels_path.clone(), self.model.clone(), self.fingerprint.clone(), self.tz)?;
            for &i in &s.ids {
                let p = &self.photos[i];
                if store.known_sha(&p.key).is_none() {
                    store.remember(p.key.clone(), p.sha.clone());
                }
            }
            s.store = store;
            s.results = read_results(&s.out);
        }
        Ok(())
    }

    // ------------------------------------------------------------ the catalogue

    fn vocab(&self, g: &Inner) -> Vec<String> {
        let mut known: Vec<String> = DEFAULT_LABELS.iter().map(|s| s.to_string()).collect();
        known.extend(g.custom.iter().filter(|c| !known.contains(c)).cloned().collect::<Vec<_>>());
        let mut used: Vec<String> =
            g.sites.iter().flat_map(|s| s.store.manual_labels_in_use()).filter(|l| !known.contains(l)).collect::<HashSet<_>>().into_iter().collect();
        used.sort();
        known.extend(used);
        known
    }

    fn compute(&self, g: &Inner) -> Vec<Value> {
        let mut out = vec![Value::Null; self.photos.len()];
        for site in &g.sites {
            let mut timeline: Vec<(PathBuf, NaiveDateTime)> =
                site.ids.iter().filter_map(|&i| self.photos[i].taken.map(|t| (self.photos[i].path.clone(), t))).collect();
            timeline.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.to_string_lossy().cmp(&b.0.to_string_lossy())));
            let mut raws: HashMap<PathBuf, (Value, bool)> = HashMap::new();
            let mut manual: HashMap<PathBuf, Vec<String>> = HashMap::new();
            for &i in &site.ids {
                let p = &self.photos[i];
                if let Some(r) = site.store.raw(&p.sha) {
                    raws.insert(p.path.clone(), (r.clone(), true));
                }
                if let Some(m) = site.store.manual(&p.sha) {
                    manual.insert(p.path.clone(), m);
                }
            }
            let decided = decide(&timeline, &raws, &manual, &self.args);
            let model_only = (!manual.is_empty()).then(|| decide(&timeline, &raws, &HashMap::new(), &self.args));
            let model = model_only.as_ref().unwrap_or(&decided);
            let event_of: HashMap<&PathBuf, String> = decided.events.iter().flat_map(|e| { let f = e.folder(); e.photos.iter().map(move |p| (p, f.clone())) }).collect();
            for &i in &site.ids {
                let p = &self.photos[i];
                let labels = decided.labels.get(&p.path).map(PhotoLabels::keywords).unwrap_or_default();
                let event = event_of.get(&p.path).cloned();
                let sortable = p.taken.is_some();
                let folder = event.clone().or_else(|| (sortable && labels == [UNIDENTIFIED]).then(|| UNSURE_DIR.to_string()));
                let source = if manual.contains_key(&p.path) { "manual" } else if raws.contains_key(&p.path) { "moosevision" } else { "none" };
                let model_json = raws.get(&p.path).zip(model.labels.get(&p.path)).map(|((raw, _), ml)| {
                    let mut inferred = serde_json::Map::new();
                    for (rule, added) in [("smoothed", &ml.smoothed), ("carried", &ml.carried), ("from_event", &ml.from_event)] {
                        if !added.is_empty() {
                            inferred.insert(rule.into(), json!(added));
                        }
                    }
                    json!({
                        "labels": ml.keywords(), "unsure": ml.keywords() == [UNIDENTIFIED],
                        "inferred": inferred, "boxes": boxes(raw),
                    })
                });
                let applied = !sortable
                    || match site.results.get(&p.resolved) {
                        Some(a) => *a == Applied { labels: labels.clone(), event: event.clone() },
                        None => labels.is_empty(),
                    };
                out[i] = json!({
                    "id": i, "rel": p.rel, "site": site.name, "v": &p.sha[..12],
                    "taken": p.taken.map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()),
                    "labels": labels, "source": source, "model": model_json,
                    "event": event, "folder": folder, "applied": applied, "sortable": sortable,
                });
            }
        }
        out
    }

    fn meta(&self, g: &Inner) -> Value {
        let count = |f: &dyn Fn(&Value) -> bool| g.photos.iter().filter(|p| f(p)).count();
        json!({
            "vocab": self.vocab(g), "custom": g.custom, "exclusive": EXCLUSIVE,
            "info_bar": self.args.label.info_bar_fraction, "animal_threshold": self.args.label.animal_threshold,
            "total": g.photos.len(),
            "manual": count(&|p| p["source"] == "manual"),
            "pending": count(&|p| p["applied"] == false),
            "out": self.args.out, "sites": g.sites.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        })
    }

    /// Recompute every photo; returns the ones that changed (a label can move its neighbours too).
    fn refresh(&self, g: &mut Inner) -> Vec<Value> {
        let new = self.compute(g);
        let changed: Vec<Value> = new.iter().enumerate().filter(|(i, p)| g.photos.get(*i) != Some(*p)).map(|(_, p)| p.clone()).collect();
        g.photos = new;
        g.cache = None;
        changed
    }

    fn catalog_json(&self, g: &mut Inner) -> Arc<String> {
        if let Some(c) = &g.cache {
            return c.clone();
        }
        let s = Arc::new(json!({"meta": self.meta(g), "photos": g.photos}).to_string());
        g.cache = Some(s.clone());
        s
    }

    fn check_labels(&self, g: &Inner, labels: &[String]) -> Result<(), ApiError> {
        if labels.is_empty() {
            return Err(ApiError::bad("give at least one label, or null to go back to moosevision's"));
        }
        let vocab = self.vocab(g);
        if let Some(bad) = labels.iter().find(|l| !vocab.contains(l)) {
            return Err(ApiError::bad(format!("unknown label {bad:?}: add it first")));
        }
        if labels.iter().collect::<HashSet<_>>().len() != labels.len() {
            return Err(ApiError::bad("a label is given twice"));
        }
        if labels.len() > 1 && labels.iter().any(|l| EXCLUSIVE.contains(&l.as_str())) {
            return Err(ApiError::bad("unidentified and no_animal can't be combined with other labels"));
        }
        Ok(())
    }

    /// Changes to the label stores and folders wait while moosevision sorts these photos.
    fn writable(&self) -> Result<(), ApiError> {
        if self.sorting.load(Ordering::Relaxed) {
            return Err(ApiError(StatusCode::CONFLICT, "moosevision is sorting these photos: wait for it to finish, or stop it".into()));
        }
        Ok(())
    }

    fn set_labels(&self, g: &mut Inner, ids: &[usize], labels: Option<Vec<String>>) -> Result<Value, ApiError> {
        self.writable()?;
        if let Some(l) = &labels {
            self.check_labels(g, l)?;
        }
        if let Some(bad) = ids.iter().find(|&&i| i >= self.photos.len()) {
            return Err(ApiError(StatusCode::NOT_FOUND, format!("no photo {bad}")));
        }
        let mut touched: HashSet<usize> = HashSet::new();
        for &i in ids {
            let p = &self.photos[i];
            g.sites[p.site].store.put_manual(&p.key, &p.sha, labels.clone());
            touched.insert(p.site);
        }
        for s in touched {
            g.sites[s].store.flush().with_context(|| format!("saving {}", g.sites[s].labels_path.display()))?;
        }
        let changed = self.refresh(g);
        Ok(json!({"photos": changed, "meta": self.meta(g)}))
    }
}

/// moosevision's boxes, as fractions of the photo above the info bar, with each box's top species.
fn boxes(raw: &Value) -> Vec<Value> {
    raw.get("detections")
        .and_then(Value::as_array)
        .map(|d| {
            d.iter()
                .map(|d| {
                    let top = d.get("species").and_then(Value::as_object).and_then(|s| {
                        s.iter().filter_map(|(k, v)| v.as_f64().map(|p| (k, p))).max_by(|a, b| a.1.total_cmp(&b.1))
                    });
                    json!({
                        "label": d.get("label"), "conf": d.get("confidence"), "box": d.get("box"),
                        "top": top.map(|(k, p)| format!("{k} {p:.2}")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Custom labels are lowercase words joined by `_` (not `-`: that separates animals in event names).
pub fn normalize_label(name: &str) -> Option<String> {
    let label: String = name.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("_");
    let ok = !label.is_empty()
        && label.len() <= 40
        && label.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    ok.then_some(label)
}

// ---------------------------------------------------------------- HTTP

pub struct ApiError(StatusCode, String);

impl ApiError {
    fn bad(msg: impl Into<String>) -> ApiError {
        ApiError(StatusCode::BAD_REQUEST, msg.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> ApiError {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{:#}", e.into()))
    }
}

type Api<T> = Result<T, ApiError>;

// ---------------------------------------------------------------- workspaces

/// The server: the open workspace (if any), the one being opened, and the database behind both.
pub struct Server {
    /// Settings shared by every workspace (flags and MOOSEVISION_*); each workspace sets its own
    /// photos, output folder, label store and per-site layout.
    base: SortArgs,
    /// where the photos are (MOOSEVISION_PHOTOS_ROOT, and the command line's photos)
    photos_root: Vec<PathBuf>,
    db: Arc<std::sync::Mutex<Db>>,
    db_path: PathBuf,
    ws: std::sync::Mutex<WsState>,
}

#[derive(Default)]
struct WsState {
    current: Option<(i64, Arc<App>)>,
    opening: Option<Opening>,
    /// the latest sort (running, or how it ended)
    job: Option<Job>,
}

/// moosevision sorting a workspace's photos: running the models where there's no result yet,
/// then placing the photos in event folders.
struct Job {
    workspace: i64,
    tracker: Arc<Tracker>,
    started: String,
    /// how it ended: the summaries, or why it failed or stopped
    ended: Option<Result<Value, String>>,
}

impl Job {
    fn json(&self) -> Value {
        let mut j = self.tracker.json();
        j["workspace"] = json!(self.workspace);
        j["started"] = json!(self.started);
        j["running"] = json!(self.ended.is_none());
        match &self.ended {
            Some(Ok(r)) => j["report"] = r.clone(),
            Some(Err(e)) => {
                j["error"] = json!(e);
                j["stopped"] = json!(e == STOPPED);
            }
            None => {}
        }
        j
    }
}

struct Opening {
    id: i64,
    progress: Arc<Tracker>,
    /// why it failed; kept until the next attempt, so the app can say so
    error: Option<String>,
}

/// The open workspace's app, for every handler that works on photos.
pub struct Current(Arc<App>);

impl FromRequestParts<Arc<Server>> for Current {
    type Rejection = ApiError;

    async fn from_request_parts(_: &mut Parts, server: &Arc<Server>) -> Result<Current, ApiError> {
        server.current().map(Current).ok_or_else(|| ApiError(StatusCode::CONFLICT, "no workspace is open: pick one first".into()))
    }
}

fn joined(inputs: &[PathBuf]) -> String {
    inputs.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join(";")
}

/// Where a new workspace's output goes unless you say, for photos outside the configured photos
/// folder: a folder next to the photos (see `Server::default_out`).
pub fn default_out(photos: &FsPath) -> PathBuf {
    let name = photos.file_name().map_or("photos".into(), |n| n.to_string_lossy().into_owned());
    photos.parent().unwrap_or(photos).join(format!("{name}-sorted"))
}

impl Server {
    pub fn new(base: SortArgs, db: Db, db_path: PathBuf) -> Server {
        let photos_root = base.inputs.clone();
        Server { base, photos_root, db: Arc::new(std::sync::Mutex::new(db)), db_path, ws: Default::default() }
    }

    /// Where the photos are, besides the command line's: see `ServeArgs::photos_root`.
    pub fn with_photos_root(mut self, roots: &[PathBuf]) -> Server {
        for r in roots.iter().map(|r| resolved(r)) {
            if !self.photos_root.contains(&r) {
                self.photos_root.push(r);
            }
        }
        self
    }

    /// Where the folder browser starts: the photos, else your home folder.
    fn browse_start(&self) -> Option<PathBuf> {
        self.photos_root.first().cloned().or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    }

    /// Where a new workspace's output goes unless you say. Photos inside the photos root
    /// (MOOSEVISION_PHOTOS_ROOT) go to the same place inside the output folder: `Site 1` of it to `<out>/Site 1`,
    /// which is where the whole folder's per-site sort puts that site, so both share its labels. (In
    /// Docker the photos are mounted read-only, so a folder next to them can't be written.) Others: next
    /// to the photos.
    fn default_out(&self, photos: &FsPath) -> PathBuf {
        for root in &self.photos_root {
            if let Ok(rel) = photos.strip_prefix(root) {
                return self.base.out.join(rel);
            }
        }
        default_out(photos)
    }

    /// The app must be able to write the output folder (labels, event folders, thumbnails): make it if
    /// it's missing, and try writing a file there.
    fn check_writable(&self, out: &FsPath) -> Result<(), ApiError> {
        let probe = out.join(format!(".moosevision-write-test-{}", std::process::id()));
        let tried = std::fs::create_dir_all(out).and_then(|_| std::fs::write(&probe, b"")).and_then(|_| std::fs::remove_file(&probe));
        tried.map_err(|e| {
            let hint = if self.photos_root.is_empty() {
                String::new()
            } else {
                format!(" Pick an output folder inside {} (in Docker, the photos are mounted read-only and only that folder can be written).", self.base.out.display())
            };
            ApiError::bad(format!("can't write to the output folder {}: {e}.{hint}", out.display()))
        })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Db> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WsState> {
        self.ws.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn current(&self) -> Option<Arc<App>> {
        self.state().current.as_ref().map(|(_, a)| a.clone())
    }

    /// The workspace given on the command line (MOOSEVISION_INPUT etc.), if any.
    fn is_cli(&self, w: &Workspace) -> bool {
        !self.base.inputs.is_empty() && w.photos == joined(&self.base.inputs) && w.out == self.base.out
    }

    fn args_for(&self, w: &Workspace) -> SortArgs {
        let mut a = self.base.clone();
        a.inputs = w.inputs();
        a.out = w.out.clone();
        a.per_site = w.per_site;
        a.labels = w.labels.clone();
        if !self.is_cli(w) {
            a.export = None; // MOOSEVISION_EXPORT names a folder inside the command line's output folder
        }
        a
    }

    /// Register the command line's photos and output folder as a workspace (or find it).
    fn cli_workspace(&self) -> Result<Workspace> {
        let photos = joined(&self.base.inputs);
        let db = self.db();
        if let Some(w) = db.find_workspace(&photos, &self.base.out)? {
            if (w.per_site, &w.labels) != (self.base.per_site, &self.base.labels) {
                db.set_layout(w.id, self.base.per_site, self.base.labels.as_deref())?;
                return Ok(db.workspace(w.id)?.expect("still there"));
            }
            return Ok(w);
        }
        let name = self.base.inputs[0].file_name().map_or("photos".into(), |n| n.to_string_lossy().into_owned());
        db.add_workspace(&name, &photos, &self.base.out, self.base.per_site, self.base.labels.as_deref())
    }

    /// Start opening a workspace in the background. The open one stays open until it's ready.
    fn open(self: &Arc<Server>, id: i64) -> Api<()> {
        self.open_with(id, false)
    }

    /// `after_sort`: the sort that's ending reopens its workspace (so it isn't refused for running).
    fn open_with(self: &Arc<Server>, id: i64, after_sort: bool) -> Api<()> {
        let w = self.db().workspace(id)?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no workspace {id}")))?;
        let progress = Arc::new(Tracker::default());
        {
            let mut st = self.state();
            if let Some(o) = &st.opening
                && o.error.is_none()
            {
                return Err(ApiError(StatusCode::CONFLICT, "another workspace is being opened; wait for it".into()));
            }
            if !after_sort && st.job.as_ref().is_some_and(|j| j.ended.is_none()) {
                return Err(ApiError(StatusCode::CONFLICT, "moosevision is sorting; wait for it to finish, or stop it".into()));
            }
            st.opening = Some(Opening { id, progress: progress.clone(), error: None });
        }
        let (server, args) = (self.clone(), self.args_for(&w));
        eprintln!("opening workspace {:?}: {} -> {}", w.name, w.photos, w.out.display());
        std::thread::spawn(move || {
            let loaded = App::load(args, Some(&server.db), &progress);
            let mut st = server.state();
            match loaded {
                Ok(app) => {
                    {
                        let g = app.inner.try_lock().expect("not shared yet");
                        let m = app.meta(&g);
                        eprintln!("{} photos in {} output folder(s); {} labelled by hand; {} change(s) not yet applied to the folders", m["total"], g.sites.len(), m["manual"], m["pending"]);
                    }
                    if let Err(e) = server.db().touch_workspace(id) {
                        eprintln!("warning: {e:#}");
                    }
                    st.current = Some((id, Arc::new(app)));
                    st.opening = None;
                }
                Err(e) => {
                    eprintln!("error: can't open workspace {:?}: {e:#}", w.name);
                    if let Some(o) = st.opening.as_mut().filter(|o| o.id == id) {
                        o.error = Some(format!("{e:#}"));
                    }
                }
            }
        });
        Ok(())
    }

    /// Sort the open workspace's photos in the background, running the models where needed.
    /// Afterwards the workspace is opened again, so the app shows the new labels.
    fn sort(self: &Arc<Server>) -> Api<()> {
        // a run writes labels.jsonl and the event folders: say now if it couldn't, not after loading the models
        if let Some(app) = self.current() {
            self.check_writable(&app.args.out)?;
        }
        let tracker = Arc::new(Tracker::default());
        let (id, app) = {
            let mut st = self.state();
            if st.job.as_ref().is_some_and(|j| j.ended.is_none()) {
                return Err(ApiError(StatusCode::CONFLICT, "moosevision is already sorting".into()));
            }
            if st.opening.as_ref().is_some_and(|o| o.error.is_none()) {
                return Err(ApiError(StatusCode::CONFLICT, "a workspace is being opened; wait for it".into()));
            }
            let Some((id, app)) = st.current.clone() else {
                return Err(ApiError(StatusCode::CONFLICT, "no workspace is open: pick one first".into()));
            };
            if app.sorting.swap(true, Ordering::Relaxed) {
                return Err(ApiError(StatusCode::CONFLICT, "moosevision is already sorting".into()));
            }
            tracker.start("starting", 0);
            st.job = Some(Job { workspace: id, tracker: tracker.clone(), started: chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(), ended: None });
            (id, app)
        };
        let mut args = app.args.clone();
        args.dry_run = false;
        args.labels_only = false;
        args.export = None; // Export is its own step in the app
        args.zip = None;
        let server = self.clone();
        eprintln!("sorting workspace {id}: {}", joined(&args.inputs));
        std::thread::spawn(move || {
            let run = run_with(&args, RunOpts { allow_models: true, verbose: false, track: Some(&tracker) });
            let ended = match run {
                Ok(r) => Ok(json!({"code": r.code, "summaries": r.summaries, "skipped": r.skipped})),
                Err(e) => {
                    let e = format!("{e:#}");
                    eprintln!("sort of workspace {id}: {e}");
                    Err(e)
                }
            };
            // the label stores changed under the open app: read the workspace again (the app
            // stays locked against changes until the new one is open). Started before the job
            // counts as ended, so whoever sees it ended sees the reopening too.
            if let Err(e) = server.open_with(id, true) {
                eprintln!("error: can't reopen workspace {id} after sorting: {}", e.1);
                app.sorting.store(false, Ordering::Relaxed);
            }
            let mut st = server.state();
            if let Some(j) = st.job.as_mut() {
                j.ended = Some(ended);
            }
        });
        Ok(())
    }

    fn status(&self) -> Api<Value> {
        let workspaces = self.db().workspaces()?;
        let st = self.state();
        let opening = st.opening.as_ref().map(|o| {
            let mut p = o.progress.json();
            p["id"] = json!(o.id);
            p["error"] = json!(o.error);
            p
        });
        let home = self.browse_start();
        // where a run would put the models (what's planned; a run says if it had to fall back)
        let engine = match crate::gpu::plan(&self.base.engine.providers, &self.base.engine.gpu, &crate::gpu::list_adapters()) {
            Ok(p) => json!({"description": p.description, "gpu": p.provider != crate::gpu::Provider::Cpu}),
            Err(e) => json!({"description": format!("CPU ({e})"), "gpu": false}),
        };
        Ok(json!({
            "engine": engine,
            "workspaces": workspaces, "current": st.current.as_ref().map(|(id, _)| id), "opening": opening,
            "job": st.job.as_ref().map(Job::json),
            "home": home, "db": self.db_path,
        }))
    }
}

async fn workspaces(State(server): State<Arc<Server>>) -> Api<Json<Value>> {
    Ok(Json(server.status()?))
}

#[derive(Deserialize)]
struct NewWorkspace {
    photos: String,
    out: Option<String>,
    name: Option<String>,
}

/// A workspace's output folder: not the photos (or around them), a folder, and writable.
fn check_out(server: &Server, photos: &FsPath, out: PathBuf) -> Result<PathBuf, ApiError> {
    let out = if out.exists() { resolved(&out) } else { out };
    if photos.starts_with(&out) {
        return Err(ApiError::bad("the output folder can't be the photos folder or contain it"));
    }
    if out.exists() && !out.is_dir() {
        return Err(ApiError::bad(format!("{} is a file, not a folder", out.display())));
    }
    server.check_writable(&out)?;
    Ok(out)
}

fn absolute_dir(raw: &str, what: &str) -> Result<PathBuf, ApiError> {
    let p = PathBuf::from(raw.trim());
    if !p.is_absolute() {
        return Err(ApiError::bad(format!("the {what} must be a full path, starting with /")));
    }
    Ok(p)
}

async fn add_workspace(State(server): State<Arc<Server>>, Json(body): Json<NewWorkspace>) -> Api<Json<Value>> {
    let photos = absolute_dir(&body.photos, "photos folder")?;
    if !photos.is_dir() {
        return Err(ApiError::bad(format!("{} is not a folder", photos.display())));
    }
    let photos = resolved(&photos);
    let out = match body.out.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
        Some(o) => absolute_dir(o, "output folder")?,
        None => server.default_out(&photos),
    };
    let out = check_out(&server, &photos, out)?;
    // one camera, or several "Site N" folders: then each site is sorted on its own
    let (p, o) = (photos.clone(), out.clone());
    let sites = tokio::task::spawn_blocking(move || {
        let images = find_images(std::slice::from_ref(&p), &o);
        (!images.is_empty()).then(|| by_site(images).len())
    })
    .await?
    .ok_or_else(|| ApiError::bad(format!("no photos (.jpg, .jpeg, .png) in {}", photos.display())))?;
    let name = body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(String::from);
    let name = name.unwrap_or_else(|| photos.file_name().map_or("photos".into(), |n| n.to_string_lossy().into_owned()));
    let w = server
        .db()
        .add_workspace(&name, &photos.to_string_lossy(), &out, sites > 1, None)
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    Ok(Json(json!({"workspace": w, "status": server.status()?})))
}

async fn open_workspace(State(server): State<Arc<Server>>, Path(id): Path<i64>) -> Api<Json<Value>> {
    server.open(id)?;
    Ok(Json(server.status()?))
}

#[derive(Deserialize)]
struct WorkspaceEdit {
    name: Option<String>,
    /// another output folder; the workspace is opened again if it's open
    out: Option<String>,
}

async fn edit_workspace(State(server): State<Arc<Server>>, Path(id): Path<i64>, Json(body): Json<WorkspaceEdit>) -> Api<Json<Value>> {
    let w = server.db().workspace(id)?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no workspace {id}")))?;
    if let Some(name) = &body.name {
        let name = name.trim();
        if name.is_empty() {
            return Err(ApiError::bad("give the workspace a name"));
        }
        server.db().rename_workspace(id, name)?;
    }
    if let Some(out) = &body.out {
        let out = absolute_dir(out, "output folder")?;
        let busy = {
            let st = server.state();
            st.job.as_ref().is_some_and(|j| j.ended.is_none() && j.workspace == id) || st.opening.as_ref().is_some_and(|o| o.id == id && o.error.is_none())
        };
        if busy {
            return Err(ApiError(StatusCode::CONFLICT, "it's being opened or sorted; wait for it".into()));
        }
        let inputs = w.inputs();
        let out = tokio::task::spawn_blocking({
            let server = server.clone();
            move || inputs.iter().try_fold(out, |out, p| check_out(&server, p, out))
        })
        .await??;
        server.db().set_out(id, &out).map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
        // the open workspace now reads and writes the new folder
        if server.state().current.as_ref().is_some_and(|(c, _)| *c == id) {
            server.open(id)?;
        }
    }
    Ok(Json(server.status()?))
}

/// Forget a workspace (its photos, output folder and labels are left as they are).
async fn remove_workspace(State(server): State<Arc<Server>>, Path(id): Path<i64>) -> Api<Json<Value>> {
    {
        let mut st = server.state();
        if st.opening.as_ref().is_some_and(|o| o.id == id && o.error.is_none()) {
            return Err(ApiError(StatusCode::CONFLICT, "it's being opened; wait for it".into()));
        }
        if st.opening.as_ref().is_some_and(|o| o.id == id) {
            st.opening = None;
        }
        if st.current.as_ref().is_some_and(|(c, _)| *c == id) {
            st.current = None;
        }
    }
    if !server.db().remove_workspace(id)? {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no workspace {id}")));
    }
    Ok(Json(server.status()?))
}

async fn start_sort(State(server): State<Arc<Server>>) -> Api<Json<Value>> {
    server.sort()?;
    Ok(Json(server.status()?))
}

async fn stop_sort(State(server): State<Arc<Server>>) -> Api<Json<Value>> {
    {
        let st = server.state();
        match st.job.as_ref().filter(|j| j.ended.is_none()) {
            Some(j) => j.tracker.request_stop(),
            None => return Err(ApiError(StatusCode::CONFLICT, "moosevision isn't sorting".into())),
        }
    }
    Ok(Json(server.status()?))
}

#[derive(Deserialize)]
struct FsQuery {
    path: Option<String>,
}

/// The folders in a folder, for picking a workspace's photos and output folder. Names only:
/// nothing is read from the files.
async fn list_folder(State(server): State<Arc<Server>>, Query(q): Query<FsQuery>) -> Api<Json<Value>> {
    let start = server.browse_start().map(|p| p.to_string_lossy().into_owned());
    let raw = q.path.filter(|p| !p.trim().is_empty()).or(start).unwrap_or_else(|| "/".into());
    let path = absolute_dir(&raw, "folder")?;
    let listing = tokio::task::spawn_blocking(move || -> Api<Value> {
        let path = resolved(&path);
        let entries = std::fs::read_dir(&path).map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("can't open {}: {e}", path.display())))?;
        let (mut dirs, mut images) = (Vec::new(), 0usize);
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let ft = e.file_type().ok();
            let is_dir = ft.is_some_and(|t| t.is_dir()) || (ft.is_some_and(|t| t.is_symlink()) && e.path().is_dir());
            if is_dir {
                dirs.push(name);
            } else if FsPath::new(&name).extension().is_some_and(|x| ["jpg", "jpeg", "png"].contains(&x.to_string_lossy().to_lowercase().as_str())) {
                images += 1;
            }
        }
        dirs.sort_by_key(|d| d.to_lowercase());
        Ok(json!({"path": path, "parent": path.parent(), "dirs": dirs, "images": images, "default_out": server.default_out(&path)}))
    })
    .await??;
    Ok(Json(listing))
}

async fn catalog(Current(app): Current) -> Response {
    let body = {
        let mut g = app.inner.lock().await;
        app.catalog_json(&mut g)
    };
    ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], body.as_ref().clone()).into_response()
}

fn photo_of(app: &App, id: usize) -> Api<&Photo> {
    app.photos.get(id).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no photo {id}")))
}

fn image_response(bytes: Vec<u8>, ctype: &'static str) -> Response {
    // URLs carry the photo's hash (?v=...), so a changed photo gets a new URL
    ([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "public, max-age=31536000, immutable")], bytes).into_response()
}

async fn image(Current(app): Current, Path(id): Path<usize>) -> Api<Response> {
    let p = photo_of(&app, id)?;
    let bytes = tokio::fs::read(&p.path).await.map_err(|e| ApiError(StatusCode::GONE, format!("can't read {}: {e}", p.rel)))?;
    let png = p.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    Ok(image_response(bytes, if png { "image/png" } else { "image/jpeg" }))
}

fn make_thumb(photo: &FsPath, cache: &FsPath) -> Result<Vec<u8>> {
    let img = image::open(photo).with_context(|| format!("reading {}", photo.display()))?;
    let small = img.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgb8();
    let mut buf = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 80).encode_image(&small)?;
    let bytes = buf.into_inner();
    // only a cache: a read-only output folder just means making it again next time
    let _ = write_atomic(cache, &String::new()).ok().and_then(|_| std::fs::write(cache, &bytes).ok());
    Ok(bytes)
}

async fn thumb(Current(app): Current, Path(id): Path<usize>) -> Api<Response> {
    let p = photo_of(&app, id)?;
    let cache = app.thumbs.join(format!("{}.jpg", &p.sha[..16]));
    if let Ok(b) = tokio::fs::read(&cache).await
        && !b.is_empty()
    {
        return Ok(image_response(b, "image/jpeg"));
    }
    let _slot = app.thumb_slots.acquire().await?;
    let path = p.path.clone();
    let bytes = tokio::task::spawn_blocking(move || make_thumb(&path, &cache)).await??;
    Ok(image_response(bytes, "image/jpeg"))
}

#[derive(Deserialize)]
struct LabelsBody {
    labels: Option<Vec<String>>,
}

async fn put_photo_labels(Current(app): Current, Path(id): Path<usize>, Json(body): Json<LabelsBody>) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    Ok(Json(app.set_labels(&mut g, &[id], body.labels)?))
}

#[derive(Deserialize)]
struct BulkBody {
    ids: Vec<usize>,
    labels: Option<Vec<String>>,
}

async fn put_bulk_labels(Current(app): Current, Json(body): Json<BulkBody>) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    Ok(Json(app.set_labels(&mut g, &body.ids, body.labels)?))
}

#[derive(Deserialize)]
struct VocabBody {
    name: String,
}

async fn add_vocab(Current(app): Current, Json(body): Json<VocabBody>) -> Api<Json<Value>> {
    let label = normalize_label(&body.name).ok_or_else(|| ApiError::bad("a label is 1-40 letters, digits or _, starting with a letter or digit"))?;
    let mut g = app.inner.lock().await;
    if app.vocab(&g).contains(&label) {
        return Err(ApiError(StatusCode::CONFLICT, format!("{label} is already a label")));
    }
    let mut custom = g.custom.clone();
    custom.push(label.clone());
    write_atomic(&app.vocab_path, &serde_json::to_string_pretty(&custom)?).with_context(|| format!("saving {}", app.vocab_path.display()))?;
    g.custom = custom;
    g.cache = None;
    Ok(Json(json!({"label": label, "meta": app.meta(&g)})))
}

async fn remove_vocab(Current(app): Current, Path(name): Path<String>) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    if !g.custom.contains(&name) {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("{name} is not a label you added")));
    }
    if g.sites.iter().any(|s| s.store.manual_labels_in_use().any(|l| l == name)) {
        return Err(ApiError(StatusCode::CONFLICT, format!("{name} is used by a photo; change those first")));
    }
    let custom: Vec<String> = g.custom.iter().filter(|c| **c != name).cloned().collect();
    write_atomic(&app.vocab_path, &serde_json::to_string_pretty(&custom)?)?;
    g.custom = custom;
    g.cache = None;
    Ok(Json(json!({"meta": app.meta(&g)})))
}

/// Settings for a re-sort from the app: never the models, never a dry run or an export of its own.
fn apply_args(app: &App) -> SortArgs {
    let mut a = app.args.clone();
    a.dry_run = false;
    a.labels_only = false;
    a.export = None;
    a.zip = None;
    a
}

async fn apply_locked(app: &Arc<App>, g: &mut Inner) -> Api<Value> {
    let args = apply_args(app);
    let report = tokio::task::spawn_blocking(move || run_with(&args, RunOpts { allow_models: false, verbose: false, track: None })).await??;
    app.reload(g)?;
    let changed = app.refresh(g);
    Ok(json!({"code": report.code, "summaries": report.summaries, "skipped": report.skipped, "photos": changed, "meta": app.meta(g)}))
}

async fn apply(Current(app): Current) -> Api<Json<Value>> {
    app.writable()?;
    let mut g = app.inner.lock().await;
    Ok(Json(apply_locked(&app, &mut g).await?))
}

#[derive(Deserialize, Default)]
struct ExportBody {
    #[serde(default)]
    zip: bool,
}

async fn export(Current(app): Current, body: Option<Json<ExportBody>>) -> Api<Json<Value>> {
    let zip = body.map(|b| b.0).unwrap_or_default().zip;
    app.writable()?;
    let mut g = app.inner.lock().await;
    // export what's in the store now: apply first if anything changed since the last sort
    let applied = if g.photos.iter().any(|p| p["applied"] == false) { Some(apply_locked(&app, &mut g).await?) } else { None };
    let mut args = apply_args(&app);
    args.zip = zip.then(String::new);
    let dest = app.args.export.clone().unwrap_or_default();
    let outs: Vec<PathBuf> = g.sites.iter().map(|s| s.out.clone()).collect();
    let reports = tokio::task::spawn_blocking(move || outs.iter().map(|o| export_site(&args, o, &dest)).collect::<Result<Vec<_>>>()).await??;
    Ok(Json(json!({"exports": reports, "applied": applied, "meta": app.meta(&g)})))
}

pub fn router(server: Arc<Server>, web: Option<&FsPath>) -> Router {
    let api = Router::new()
        .route("/api/workspaces", get(workspaces).post(add_workspace))
        .route("/api/workspaces/{id}", put(edit_workspace).delete(remove_workspace))
        .route("/api/workspaces/{id}/open", post(open_workspace))
        .route("/api/fs", get(list_folder))
        .route("/api/sort", post(start_sort))
        .route("/api/sort/stop", post(stop_sort))
        .route("/api/catalog", get(catalog))
        .route("/api/photos/{id}/image", get(image))
        .route("/api/photos/{id}/thumb", get(thumb))
        .route("/api/photos/{id}/labels", put(put_photo_labels))
        .route("/api/labels", put(put_bulk_labels))
        .route("/api/vocab", post(add_vocab))
        .route("/api/vocab/{name}", delete(remove_vocab))
        .route("/api/apply", post(apply))
        .route("/api/export", post(export))
        .with_state(server);
    match web {
        Some(dir) => {
            let index = tower_http::services::ServeFile::new(dir.join("index.html"));
            api.fallback_service(tower_http::services::ServeDir::new(dir).fallback(index))
        }
        None => api.fallback(|| async { ApiError(StatusCode::NOT_FOUND, "not found".into()) }),
    }
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}

pub fn run(a: ServeArgs) -> Result<u8> {
    let addr: SocketAddr = a.listen.parse().with_context(|| format!("--listen {:?}: expected an address like 127.0.0.1:8080", a.listen))?;
    CameraTz::parse(&a.sort.camera_tz)?;
    Manifest::load(&a.sort.engine.models)?;
    let mut base = a.sort.clone();
    base.inputs = base.inputs.iter().map(|p| resolved(p)).collect();
    base.out = std::path::absolute(&base.out)?;
    let db_path = a.db.clone().unwrap_or_else(crate::db::default_path);
    let server = Arc::new(Server::new(base, Db::open(&db_path)?, db_path.clone()).with_photos_root(&a.photos_root));
    eprintln!("workspaces in {}", db_path.display());
    // Photos given on the command line (MOOSEVISION_INPUT) become a workspace; MOOSEVISION_PHOTOS_ROOT
    // never does. Open the one used last, so a restart (or an update) comes back where you were.
    let cli = if server.base.inputs.is_empty() { None } else { Some(server.cli_workspace()?) };
    let last = server.db().workspaces()?.into_iter().find(|w| w.opened.is_some());
    let first = last.or(cli);
    match first {
        Some(w) => server.open(w.id).map_err(|e| anyhow::anyhow!(e.1))?,
        None => eprintln!("no workspace yet: pick a photos folder in the app"),
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("can't listen on {addr}"))?;
        eprintln!("moose-review API on http://{addr}{}", if a.web.is_some() { " (with the app)" } else { "" });
        axum::serve(listener, router(server, a.web.as_deref())).with_graceful_shutdown(shutdown()).await?;
        anyhow::Ok(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use clap::Parser;
    use tower::ServiceExt;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        s: SortArgs,
    }

    /// A JPEG with an EXIF capture time.
    pub fn jpeg_taken(when: &str) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(32, 24, image::Rgb([90, 120, 60])).write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
        let jpeg = buf.into_inner();
        let mut tiff: Vec<u8> = b"II*\0".to_vec();
        tiff.extend(8u32.to_le_bytes());
        // IFD0: one entry, the Exif IFD pointer
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x8769u16.to_le_bytes());
        tiff.extend(4u16.to_le_bytes());
        tiff.extend(1u32.to_le_bytes());
        tiff.extend(26u32.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        // Exif IFD: DateTimeOriginal
        tiff.extend(1u16.to_le_bytes());
        tiff.extend(0x9003u16.to_le_bytes());
        tiff.extend(2u16.to_le_bytes());
        tiff.extend(20u32.to_le_bytes());
        tiff.extend(44u32.to_le_bytes());
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(when.as_bytes());
        tiff.push(0);
        let mut seg = b"Exif\0\0".to_vec();
        seg.extend(tiff);
        let mut out = jpeg[..2].to_vec();
        out.extend([0xFF, 0xE1]);
        out.extend(((seg.len() + 2) as u16).to_be_bytes());
        out.extend(seg);
        out.extend(&jpeg[2..]);
        out
    }

    const MANIFEST_JSON: &str = r#"{"megadetector": {"file": "md.onnx", "version": "MDV5A", "image_size": 1280, "stride": 64, "iou_threshold": 0.45, "categories": {"0": "animal"}},
        "bioclip": {"file": "b.onnx", "model": "bioclip", "image_size": 224, "mean": [0,0,0], "std": [1,1,1], "prompt_templates": ["a photo of {}."], "prompts": {}, "logit_scale": 100}}"#;

    struct Setup {
        _dir: tempfile::TempDir,
        out: PathBuf,
        app: Arc<Server>,
    }

    /// A server with this app open, as workspace 0.
    fn serving(app: App) -> Arc<Server> {
        let server = Server::new(app.args.clone(), Db::in_memory().unwrap(), PathBuf::from(":memory:"));
        server.state().current = Some((0, Arc::new(app)));
        Arc::new(server)
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos/Site 3");
        let (models, out) = (dir.path().join("models"), dir.path().join("sorted"));
        std::fs::create_dir_all(&photos).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("manifest.json"), MANIFEST_JSON).unwrap();
        for (name, t) in [("a.jpg", "2024:10:08 18:14:50"), ("b.jpg", "2024:10:08 18:14:55"), ("c.jpg", "2024:10:08 19:30:00")] {
            let mut bytes = jpeg_taken(t);
            bytes.extend(name.as_bytes()); // different content per photo
            std::fs::write(photos.join(name), bytes).unwrap();
        }
        let args = T::parse_from(["t", photos.to_str().unwrap(), "-o", out.to_str().unwrap(), "--models", models.to_str().unwrap()]).s;
        let app = App::load(args, None, &Tracker::default()).unwrap();
        // moosevision saw a moose in a and b; c it never saw
        {
            let mut g = app.inner.try_lock().unwrap();
            let moose = json!({"detections": [{"label": "animal", "confidence": 0.9, "box": [0.1, 0.1, 0.5, 0.5], "species": {"moose": 0.9, "deer": 0.1}}]});
            for p in &app.photos[..2] {
                g.sites[0].store.append(&p.key, &p.sha, &moose).unwrap();
            }
            app.refresh(&mut g);
        }
        Setup { _dir: dir, out, app: serving(app) }
    }

    async fn call(app: &Arc<Server>, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value, Vec<u8>) {
        let req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        let req = req.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        let res = router(app.clone(), None).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = to_bytes(res.into_body(), 1 << 24).await.unwrap().to_vec();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null), bytes)
    }

    #[tokio::test]
    async fn label_apply_and_export() {
        let s = setup();
        let (st, cat, _) = call(&s.app, "GET", "/api/catalog", None).await;
        assert_eq!(st, StatusCode::OK);
        let photos = cat["photos"].as_array().unwrap();
        assert_eq!(photos.len(), 3);
        assert_eq!(photos[0]["rel"], "a.jpg");
        assert_eq!(photos[0]["labels"], json!(["moose"]));
        assert_eq!(photos[0]["source"], "moosevision");
        assert_eq!(photos[0]["model"]["boxes"][0]["top"], "moose 0.90");
        assert_eq!(photos[2]["source"], "none");
        assert_eq!(cat["meta"]["pending"], 2); // never sorted yet

        // a person says b is a deer, and c (never seen by the models) a bobcat
        let (st, _, _) = call(&s.app, "PUT", "/api/photos/1/labels", Some(json!({"labels": ["bobcat"]}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST); // not a label yet
        let (st, v, _) = call(&s.app, "POST", "/api/vocab", Some(json!({"name": "Bob Cat"}))).await;
        assert_eq!((st, v["label"].clone()), (StatusCode::OK, json!("bob_cat")));
        let (st, v, _) = call(&s.app, "PUT", "/api/photos/1/labels", Some(json!({"labels": ["deer"]}))).await;
        assert_eq!(st, StatusCode::OK);
        let by_id = |v: &Value, id: u64| v["photos"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap();
        assert_eq!(by_id(&v, 1)["labels"], json!(["deer"]));
        assert_eq!(by_id(&v, 1)["model"]["labels"], json!(["moose"])); // what moosevision said
        assert_eq!(by_id(&v, 0)["event"], "2024-10-08_181450_moose-deer"); // its neighbour's event is renamed
        let (st, _, _) = call(&s.app, "PUT", "/api/labels", Some(json!({"ids": [2], "labels": ["bob_cat"]}))).await;
        assert_eq!(st, StatusCode::OK);
        let (st, _, _) = call(&s.app, "PUT", "/api/labels", Some(json!({"ids": [2], "labels": ["moose", "no_animal"]}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _, _) = call(&s.app, "DELETE", "/api/vocab/bob_cat", None).await;
        assert_eq!(st, StatusCode::CONFLICT); // in use
        let store = std::fs::read_to_string(s.out.join("labels.jsonl")).unwrap();
        assert!(store.contains(r#""manual":{"labels":["deer"]"#) || store.contains(r#""manual": {"labels": ["deer"]"#), "{store}");

        // apply: folders follow the manual labels; nothing is sent to the models
        let (st, v, _) = call(&s.app, "POST", "/api/apply", None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["meta"]["pending"], 0);
        assert!(s.out.join("2024-10-08_181450_moose-deer/b.jpg").exists());
        assert!(s.out.join("2024-10-08_193000_bob_cat/c.jpg").exists());
        let results = std::fs::read_to_string(s.out.join("results.jsonl")).unwrap();
        let b: Value = results.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|r| r["path"].as_str().unwrap().ends_with("b.jpg")).unwrap();
        assert_eq!((b["source"].clone(), b["labels"].clone(), b["model_labels"].clone()), (json!("manual"), json!(["deer"]), json!(["moose"])));

        // revert b to moosevision's label
        let (_, v, _) = call(&s.app, "PUT", "/api/photos/1/labels", Some(json!({"labels": null}))).await;
        assert_eq!(by_id(&v, 1)["labels"], json!(["moose"]));
        assert_eq!(v["meta"]["pending"], 2); // b moves back, so a's event changes too

        // export applies first, then tags copies
        let (st, v, _) = call(&s.app, "POST", "/api/export", Some(json!({"zip": true}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["exports"][0]["tagged"], 3); // a, b and the bobcat
        let copy = std::fs::read(s.out.join("2024-10-08_181450_moose/b.jpg")).unwrap();
        assert_eq!(crate::xmp::read_keywords(&copy), Some(vec!["moose".to_string()]));
        assert!(PathBuf::from(format!("{}.zip", s.out.display())).exists());

        // pictures
        let (st, _, bytes) = call(&s.app, "GET", "/api/photos/2/thumb", None).await;
        assert_eq!(st, StatusCode::OK);
        assert!(bytes.starts_with(&[0xFF, 0xD8]));
        let (st, _, _) = call(&s.app, "GET", "/api/photos/9/image", None).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    /// Pick a folder, open it as a workspace, label a photo; the second open reads no photo again.
    #[tokio::test]
    async fn workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cams");
        for site in ["Site 1", "Site 2"] {
            std::fs::create_dir_all(root.join(site)).unwrap();
            let mut bytes = jpeg_taken("2024:10:08 18:14:50");
            bytes.extend(site.as_bytes());
            std::fs::write(root.join(site).join("a.jpg"), bytes).unwrap();
        }
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("manifest.json"), MANIFEST_JSON).unwrap();
        let base = T::parse_from(["t", "--models", models.to_str().unwrap()]).s;
        let db_path = dir.path().join("moosevision.db");
        let server = Arc::new(Server::new(base, Db::open(&db_path).unwrap(), db_path.clone()));

        // nothing open yet
        let (st, _, _) = call(&server, "GET", "/api/catalog", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        // browse to the photos
        let uri = format!("/api/fs?path={}", dir.path().display()).replace(' ', "%20");
        let (st, v, _) = call(&server, "GET", &uri, None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["dirs"], json!(["cams", "models"]));
        let (st, _, _) = call(&server, "GET", "/api/fs?path=relative/path", None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let photos = root.to_str().unwrap();
        let (st, _, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": models.to_str().unwrap()}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST); // no photos there
        let (st, _, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": photos, "out": dir.path().to_str().unwrap()}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST); // output folder contains the photos
        let (st, v, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": photos}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let w = v["workspace"].clone();
        assert_eq!((w["name"].clone(), w["per_site"].clone()), (json!("cams"), json!(true)));
        let out = resolved(dir.path()).join("cams-sorted");
        assert_eq!(w["out"], json!(out));
        let (st, _, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": photos}))).await;
        assert_eq!(st, StatusCode::CONFLICT); // already there

        async fn open(server: &Arc<Server>, id: &Value) -> Value {
            let (st, v, _) = call(server, "POST", &format!("/api/workspaces/{id}/open"), None).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            for _ in 0..500 {
                let (_, v, _) = call(server, "GET", "/api/workspaces", None).await;
                assert!(v["opening"]["error"].is_null(), "{v}");
                if v["opening"].is_null() {
                    return v;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("never opened");
        }
        let v = open(&server, &w["id"]).await;
        assert_eq!(v["current"], w["id"]);
        assert!(v["workspaces"][0]["opened"].is_string());
        let (_, cat, _) = call(&server, "GET", "/api/catalog", None).await;
        assert_eq!(cat["meta"]["sites"], json!(["Site 1", "Site 2"]));
        let (st, _, _) = call(&server, "PUT", "/api/photos/1/labels", Some(json!({"labels": ["deer"]}))).await;
        assert_eq!(st, StatusCode::OK);
        assert!(out.join("Site 2/labels.jsonl").exists());

        // what was read is in the database, so opening again reads nothing new
        assert_eq!(server.db().files_under(&[root.clone()]).unwrap().len(), 2);
        let v = open(&server, &w["id"]).await;
        assert_eq!(v["current"], w["id"]);
        let (_, cat, _) = call(&server, "GET", "/api/catalog", None).await;
        assert_eq!(cat["photos"][1]["labels"], json!(["deer"]));
        assert_eq!(cat["photos"][1]["taken"], "2024-10-08T18:14:50");

        let (st, v, _) = call(&server, "PUT", &format!("/api/workspaces/{}", w["id"]), Some(json!({"name": "Moose cams"}))).await;
        assert_eq!((st, v["workspaces"][0]["name"].clone()), (StatusCode::OK, json!("Moose cams")));
        let (st, v, _) = call(&server, "DELETE", &format!("/api/workspaces/{}", w["id"]), None).await;
        assert_eq!((st, v["current"].clone(), v["workspaces"].clone()), (StatusCode::OK, Value::Null, json!([])));
        assert!(out.join("Site 2/labels.jsonl").exists()); // forgetting a workspace leaves its files
    }

    async fn settle(server: &Arc<Server>) -> Value {
        for _ in 0..1000 {
            let (_, v, _) = call(server, "GET", "/api/workspaces", None).await;
            let job_running = v["job"]["running"] == true;
            let opening = !v["opening"].is_null() && v["opening"]["error"].is_null();
            if !job_running && !opening {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("never settled");
    }

    /// Sorting from the app: a run that needs no models places the photos; a new photo needs the
    /// models (missing here), which fails cleanly; a stopped run says so.
    #[tokio::test]
    async fn sort_job() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("cam");
        std::fs::create_dir_all(&photos).unwrap();
        for (name, t) in [("a.jpg", "2024:10:08 18:14:50"), ("b.jpg", "2024:10:08 18:14:55")] {
            let mut bytes = jpeg_taken(t);
            bytes.extend(name.as_bytes());
            std::fs::write(photos.join(name), bytes).unwrap();
        }
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("manifest.json"), MANIFEST_JSON).unwrap();
        let base = T::parse_from(["t", "--models", models.to_str().unwrap()]).s;
        let server = Arc::new(Server::new(base, Db::in_memory().unwrap(), PathBuf::from(":memory:")));
        let (st, _, _) = call(&server, "POST", "/api/sort", None).await;
        assert_eq!(st, StatusCode::CONFLICT); // nothing open
        let (_, v, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": photos}))).await;
        let id = v["workspace"]["id"].clone();
        call(&server, "POST", &format!("/api/workspaces/{id}/open"), None).await;
        settle(&server).await;
        // moosevision has seen a already; a person labelled b
        {
            let app = server.current().unwrap();
            let mut g = app.inner.lock().await;
            let moose = json!({"detections": [{"label": "animal", "confidence": 0.9, "box": [0.1, 0.1, 0.5, 0.5], "species": {"moose": 0.9, "deer": 0.1}}]});
            let p = &app.photos[0];
            g.sites[0].store.append(&p.key, &p.sha, &moose).unwrap();
        }
        let (st, _, _) = call(&server, "PUT", "/api/photos/1/labels", Some(json!({"labels": ["deer"]}))).await;
        assert_eq!(st, StatusCode::OK);

        let (st, v, _) = call(&server, "POST", "/api/sort", None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let v = settle(&server).await;
        assert_eq!(v["job"]["running"], false);
        assert!(v["job"]["error"].is_null(), "{v}");
        assert_eq!(v["job"]["report"]["code"], 0, "{v}");
        let out = resolved(dir.path()).join("cam-sorted");
        assert!(out.join("2024-10-08_181450_moose-deer/a.jpg").exists());
        let (_, cat, _) = call(&server, "GET", "/api/catalog", None).await;
        assert_eq!(cat["meta"]["pending"], 0); // reopened after the run: the folders match

        // a new photo needs the models, which aren't there
        let mut bytes = jpeg_taken("2024:10:09 07:00:00");
        bytes.extend(b"c.jpg");
        std::fs::write(photos.join("c.jpg"), bytes).unwrap();
        call(&server, "POST", "/api/sort", None).await;
        let v = settle(&server).await;
        assert!(v["job"]["error"].as_str().is_some_and(|e| !e.is_empty()), "{v}");
        assert_eq!(v["job"]["stopped"], false);
        let (_, cat, _) = call(&server, "GET", "/api/catalog", None).await;
        assert_eq!(cat["meta"]["total"], 3); // the new photo is in the app now, without labels
        let (st, _, _) = call(&server, "PUT", "/api/photos/2/labels", Some(json!({"labels": ["elk"]}))).await;
        assert_eq!(st, StatusCode::OK); // changes are allowed again

        // while a run is going, the label stores are the run's alone
        let app = server.current().unwrap();
        app.sorting.store(true, Ordering::Relaxed);
        let (st, v, _) = call(&server, "PUT", "/api/photos/0/labels", Some(json!({"labels": ["elk"]}))).await;
        assert_eq!(st, StatusCode::CONFLICT, "{v}");
        let (st, _, _) = call(&server, "POST", "/api/apply", None).await;
        assert_eq!(st, StatusCode::CONFLICT);
        app.sorting.store(false, Ordering::Relaxed);
        let (st, _, _) = call(&server, "POST", "/api/sort/stop", None).await;
        assert_eq!(st, StatusCode::CONFLICT); // nothing to stop

        // a stopped run
        let tracker = Tracker::default();
        tracker.request_stop();
        let err = run_with(&app.args, RunOpts { allow_models: true, verbose: false, track: Some(&tracker) }).err().unwrap();
        assert_eq!(err.to_string(), STOPPED);
    }

    /// Output folders must be writable (in Docker the photos are read-only): a folder inside the
    /// configured photos folder defaults to the same place in its output folder; a read-only output
    /// is refused when the workspace is made, changed or sorted, and can be changed.
    #[cfg(unix)]
    #[tokio::test]
    async fn output_folders_must_be_writable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = resolved(dir.path()).join("cams");
        std::fs::create_dir_all(root.join("Site 1")).unwrap();
        std::fs::write(root.join("Site 1/a.jpg"), jpeg_taken("2024:10:08 18:14:50")).unwrap();
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("manifest.json"), MANIFEST_JSON).unwrap();
        let sorted = resolved(dir.path()).join("sorted");
        // as in Docker: a photos root and an output folder, and no workspace until one is picked
        let base = T::parse_from(["t", "-o", sorted.to_str().unwrap(), "--models", models.to_str().unwrap()]).s;
        let server = Arc::new(Server::new(base, Db::in_memory().unwrap(), PathBuf::from(":memory:")).with_photos_root(std::slice::from_ref(&root)));
        let (_, v, _) = call(&server, "GET", "/api/workspaces", None).await;
        assert_eq!((v["workspaces"].clone(), v["home"].clone()), (json!([]), json!(root))); // none made; browsing starts at the photos
        let site1 = root.join("Site 1");
        let readonly = resolved(dir.path()).join("readonly");
        std::fs::create_dir_all(&readonly).unwrap();
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(readonly.join("x"), b"").is_ok() {
            return; // running as root: permissions don't stop anything, nothing to test
        }

        // the default for Site 1: where the whole folder's per-site sort puts it
        let uri = format!("/api/fs?path={}", site1.display()).replace(' ', "%20");
        let (_, v, _) = call(&server, "GET", &uri, None).await;
        assert_eq!(v["default_out"], json!(sorted.join("Site 1")));

        let (st, v, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": site1, "out": readonly}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(v["error"].as_str().unwrap().contains("can't write to the output folder"), "{v}");
        let (st, v, _) = call(&server, "POST", "/api/workspaces", Some(json!({"photos": site1}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let id = v["workspace"]["id"].clone();
        assert_eq!(v["workspace"]["out"], json!(sorted.join("Site 1")));
        assert!(sorted.join("Site 1").is_dir()); // made, and writable

        // changing the output folder: refused when read-only, else saved
        let (st, _, _) = call(&server, "PUT", &format!("/api/workspaces/{id}"), Some(json!({"out": readonly}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let other = resolved(dir.path()).join("elsewhere");
        let (st, v, _) = call(&server, "PUT", &format!("/api/workspaces/{id}"), Some(json!({"out": other}))).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["workspaces"][0]["out"], json!(other));

        // a run checks before it starts
        call(&server, "POST", &format!("/api/workspaces/{id}/open"), None).await;
        settle(&server).await;
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (st, v, _) = call(&server, "POST", "/api/sort", None).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(v["error"].as_str().unwrap().contains(&format!("inside {}", sorted.display())), "{v}");
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn label_names() {
        assert_eq!(normalize_label(" Black Bear "), Some("black_bear".into()));
        assert_eq!(normalize_label("red-fox"), None);
        assert_eq!(normalize_label("_x"), None);
        assert_eq!(normalize_label(""), None);
    }
}
