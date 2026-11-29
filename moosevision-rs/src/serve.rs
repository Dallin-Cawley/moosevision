//! `moosevision serve`: the API behind moose-review, the browser app for checking and correcting labels.
//!
//! There is one source of labels: the label store (`labels.jsonl`), keyed by each photo's SHA-256.
//! moosevision's own labels are the starting point; a label a person gives (`"manual"`) replaces them
//! and no rule changes it. Labelling only writes the store. `POST /api/apply` re-sorts the event
//! folders from the store (never running the models), and `POST /api/export` makes tagged copies.
//!
//! Photos are addressed by their number in the catalogue, never by a path from the request.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::extract::{Path, State};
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
use crate::exiftime::capture_time;
use crate::labeler::{fingerprint, model_name};
use crate::models::Manifest;
use crate::rules::{NO_ANIMAL, PhotoLabels, UNIDENTIFIED, UNSURE_DIR};
use crate::sort::{RunOpts, by_site, decide, export_site, find_images, parallel_map, run_with, site_dirs};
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
    pub fn load(args: SortArgs) -> Result<App> {
        CameraTz::parse(&args.camera_tz)?;
        let tz = CameraTz::parse(&args.camera_tz)?;
        let manifest = Manifest::load(&args.engine.models)?;
        let (model, fp) = (model_name(&manifest), fingerprint(&manifest, &args.label));
        let images = find_images(&args.inputs, &args.out);
        if images.is_empty() {
            bail!("no images found in {:?}", args.inputs);
        }
        let groups = by_site(images);
        if groups.len() > 1 && !args.per_site {
            bail!("the photos span {} camera sites: set --per-site (MOOSEVISION_PER_SITE=true), as for sorting", groups.len());
        }
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let mut photos: Vec<Photo> = Vec::new();
        let mut sites: Vec<Site> = Vec::new();
        for (site_no, paths) in groups {
            let (out, labels) = site_dirs(&args, site_no);
            let labels_path = labels.unwrap_or_else(|| out.join("labels.jsonl"));
            let mut store = LabelStore::open(labels_path.clone(), model.clone(), fp.clone(), tz)?;
            let times = parallel_map(&paths, threads, |p| capture_time(p));
            let keys: Vec<Option<(String, u64, i128)>> = parallel_map(&paths, threads, |p| file_key(p).ok());
            // content hashes for photos the store doesn't know yet
            let unknown: Vec<usize> = (0..paths.len()).filter(|&i| keys[i].as_ref().is_some_and(|k| store.known_sha(k).is_none())).collect();
            if !unknown.is_empty() {
                eprintln!("reading {} photo(s) the label store doesn't know yet", unknown.len());
            }
            let hashed: Vec<Option<String>> = parallel_map(&unknown, threads, |&i| std::fs::read(&paths[i]).ok().map(|b| sha256_hex(&b)));
            for (i, sha) in unknown.iter().zip(hashed) {
                if let (Some(k), Some(sha)) = (&keys[*i], sha) {
                    store.remember(k.clone(), sha);
                }
            }
            let site = sites.len();
            let mut ids = Vec::new();
            for ((path, taken), key) in paths.into_iter().zip(times).zip(keys) {
                let Some(key) = key else {
                    eprintln!("warning: can't read {}, left out", path.display());
                    continue;
                };
                let Some(sha) = store.known_sha(&key).cloned() else { continue };
                ids.push(photos.len());
                photos.push(Photo { rel: rel_name(&path, &args.inputs), resolved: resolved(&path), path, site, taken, key, sha });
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

    fn set_labels(&self, g: &mut Inner, ids: &[usize], labels: Option<Vec<String>>) -> Result<Value, ApiError> {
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
type AppState = State<Arc<App>>;

async fn catalog(State(app): AppState) -> Response {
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

async fn image(State(app): AppState, Path(id): Path<usize>) -> Api<Response> {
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

async fn thumb(State(app): AppState, Path(id): Path<usize>) -> Api<Response> {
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

async fn put_photo_labels(State(app): AppState, Path(id): Path<usize>, Json(body): Json<LabelsBody>) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    Ok(Json(app.set_labels(&mut g, &[id], body.labels)?))
}

#[derive(Deserialize)]
struct BulkBody {
    ids: Vec<usize>,
    labels: Option<Vec<String>>,
}

async fn put_bulk_labels(State(app): AppState, Json(body): Json<BulkBody>) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    Ok(Json(app.set_labels(&mut g, &body.ids, body.labels)?))
}

#[derive(Deserialize)]
struct VocabBody {
    name: String,
}

async fn add_vocab(State(app): AppState, Json(body): Json<VocabBody>) -> Api<Json<Value>> {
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

async fn remove_vocab(State(app): AppState, Path(name): Path<String>) -> Api<Json<Value>> {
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
    let report = tokio::task::spawn_blocking(move || run_with(&args, RunOpts { allow_models: false, verbose: false })).await??;
    app.reload(g)?;
    let changed = app.refresh(g);
    Ok(json!({"code": report.code, "summaries": report.summaries, "skipped": report.skipped, "photos": changed, "meta": app.meta(g)}))
}

async fn apply(State(app): AppState) -> Api<Json<Value>> {
    let mut g = app.inner.lock().await;
    Ok(Json(apply_locked(&app, &mut g).await?))
}

#[derive(Deserialize, Default)]
struct ExportBody {
    #[serde(default)]
    zip: bool,
}

async fn export(State(app): AppState, body: Option<Json<ExportBody>>) -> Api<Json<Value>> {
    let zip = body.map(|b| b.0).unwrap_or_default().zip;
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

pub fn router(app: Arc<App>, web: Option<&FsPath>) -> Router {
    let api = Router::new()
        .route("/api/catalog", get(catalog))
        .route("/api/photos/{id}/image", get(image))
        .route("/api/photos/{id}/thumb", get(thumb))
        .route("/api/photos/{id}/labels", put(put_photo_labels))
        .route("/api/labels", put(put_bulk_labels))
        .route("/api/vocab", post(add_vocab))
        .route("/api/vocab/{name}", delete(remove_vocab))
        .route("/api/apply", post(apply))
        .route("/api/export", post(export))
        .with_state(app);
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
    let app = Arc::new(App::load(a.sort)?);
    {
        let g = app.inner.try_lock().expect("not shared yet");
        let m = app.meta(&g);
        eprintln!("{} photos in {} output folder(s); {} labelled by hand; {} change(s) not yet applied to the folders", m["total"], g.sites.len(), m["manual"], m["pending"]);
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("can't listen on {addr}"))?;
        eprintln!("moose-review API on http://{addr}{}", if a.web.is_some() { " (with the app)" } else { "" });
        axum::serve(listener, router(app, a.web.as_deref())).with_graceful_shutdown(shutdown()).await?;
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
        app: Arc<App>,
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
        let app = App::load(args).unwrap();
        // moosevision saw a moose in a and b; c it never saw
        {
            let mut g = app.inner.try_lock().unwrap();
            let moose = json!({"detections": [{"label": "animal", "confidence": 0.9, "box": [0.1, 0.1, 0.5, 0.5], "species": {"moose": 0.9, "deer": 0.1}}]});
            for i in 0..2 {
                let p = &app.photos[i];
                g.sites[0].store.append(&p.key, &p.sha, &moose).unwrap();
            }
            app.refresh(&mut g);
        }
        Setup { _dir: dir, out, app: Arc::new(app) }
    }

    async fn call(app: &Arc<App>, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value, Vec<u8>) {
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

    #[test]
    fn label_names() {
        assert_eq!(normalize_label(" Black Bear "), Some("black_bear".into()));
        assert_eq!(normalize_label("red-fox"), None);
        assert_eq!(normalize_label("_x"), None);
        assert_eq!(normalize_label(""), None);
    }
}
