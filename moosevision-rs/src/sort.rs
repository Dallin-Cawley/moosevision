//! `moosevision sort` (port of `sorting/run.py`), with photo preparation on worker threads:
//! while the GPU/CPU runs the models on one photo, other threads read, hash and letterbox the next.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use chrono::NaiveDateTime;
use image::RgbImage;
use serde_json::{Value, json};

use crate::config::SortArgs;
use crate::exiftime::capture_time;
use crate::gpu;
use crate::imaging::{Letterboxed, crop, decode, letterbox};
use crate::labeler::{fingerprint, labels_from_raw, model_name, species_candidates};
use crate::models::{BioClip, Manifest, MegaDetector};
use crate::camtz::CameraTz;
use crate::output::{Placer, write_events_csv};
use crate::rules::{PhotoLabels, UNIDENTIFIED, UNSURE_DIR, carry_moose, fill_from_events, group_events, smooth};
use crate::store::{LabelStore, file_key, sha256_hex};

const IMAGE_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

pub fn find_images(inputs: &[PathBuf], exclude: &Path) -> Vec<PathBuf> {
    let exclude = crate::store::resolved(exclude);
    let is_image = |p: &Path| {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        !name.starts_with("._") && p.extension().is_some_and(|e| IMAGE_EXTS.contains(&e.to_string_lossy().to_lowercase().as_str()))
    };
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for item in inputs {
        if item.is_file() {
            if is_image(item) && seen.insert(item.clone()) {
                out.push(item.clone());
            }
            continue;
        }
        let walker = walkdir::WalkDir::new(item).sort_by_file_name().into_iter().filter_entry(|e| {
            !(e.file_type().is_dir() && crate::store::resolved(e.path()) == exclude)
        });
        for e in walker.filter_map(|e| e.ok()) {
            if e.file_type().is_file() && is_image(e.path()) && seen.insert(e.path().to_path_buf()) {
                out.push(e.into_path());
            }
        }
    }
    out
}

pub fn site_of(path: &Path) -> Option<u32> {
    path.components().find_map(|c| {
        let s = c.as_os_str().to_string_lossy().trim().to_lowercase();
        let rest = s.strip_prefix("site")?.trim();
        (!rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit())).then(|| rest.parse().ok()).flatten()
    })
}

/// How a run may go: the review app re-sorts without ever running the models.
#[derive(Clone, Copy, Default)]
pub struct RunOpts<'a> {
    /// Run the models on photos without a current result. Off: such photos are skipped.
    pub allow_models: bool,
    /// Print one line per photo.
    pub verbose: bool,
    /// Report how far the run has got, and stop it when asked (the review app's jobs).
    pub track: Option<&'a Tracker>,
}

/// How far a long piece of work has got, read from another thread, which can also ask it to stop.
#[derive(Default)]
pub struct Tracker {
    phase: Mutex<String>,
    done: AtomicUsize,
    total: AtomicUsize,
    started: Mutex<Option<Instant>>,
    stop: AtomicBool,
    /// problems worth showing (a photo that couldn't be read, …), the first few hundred
    notes: Mutex<Vec<String>>,
}

const MAX_NOTES: usize = 200;

impl Tracker {
    /// A new phase: `total` steps (0: not counted).
    pub fn start(&self, phase: impl Into<String>, total: usize) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = phase.into();
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    pub fn tick(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn note(&self, line: impl Into<String>) {
        let mut n = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        if n.len() < MAX_NOTES {
            n.push(line.into());
        }
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// `{phase, done, total, secs, stopping, notes}`; `secs` is the time spent in this phase.
    pub fn json(&self) -> Value {
        let phase = self.phase.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let secs = self.started.lock().unwrap_or_else(|e| e.into_inner()).map_or(0.0, |t| t.elapsed().as_secs_f64());
        json!({
            "phase": phase, "done": self.done.load(Ordering::Relaxed), "total": self.total.load(Ordering::Relaxed),
            "secs": (secs * 10.0).round() / 10.0, "stopping": self.stopping(),
            "notes": *self.notes.lock().unwrap_or_else(|e| e.into_inner()),
        })
    }
}

/// The run was asked to stop. What it labelled so far is in the label store.
pub const STOPPED: &str = "stopped before the end; the photos labelled so far are kept and the folders weren't changed";

#[derive(Debug, Default)]
pub struct RunReport {
    pub code: u8,
    /// One summary line per output folder.
    pub summaries: Vec<String>,
    /// Photos left out because they have neither a model result nor a person's labels (models off).
    pub skipped: usize,
}

pub fn run(args: SortArgs) -> Result<u8> {
    if args.inputs.is_empty() {
        bail!("give the photo folders to sort (or set MOOSEVISION_INPUT)");
    }
    Ok(run_with(&args, RunOpts { allow_models: true, verbose: true, track: None })?.code)
}

/// The photos of each camera site, sites in order and photos outside any `Site N` last.
pub fn by_site(images: Vec<PathBuf>) -> Vec<(Option<u32>, Vec<PathBuf>)> {
    let mut by_site: BTreeMap<Option<u32>, Vec<PathBuf>> = BTreeMap::new();
    for p in images {
        by_site.entry(site_of(&p)).or_default().push(p);
    }
    let mut sites: Vec<(Option<u32>, Vec<PathBuf>)> = by_site.into_iter().collect();
    sites.sort_by_key(|(s, _)| (s.is_none(), s.unwrap_or(0)));
    sites
}

/// Where a site's output goes, and its label store (`None`: `<out>/labels.jsonl`).
pub fn site_dirs(args: &SortArgs, site: Option<u32>) -> (PathBuf, Option<PathBuf>) {
    if args.per_site {
        (args.out.join(site.map_or("unknown-site".into(), |n| format!("Site {n}"))), None)
    } else {
        (args.out.clone(), args.labels.clone())
    }
}

pub fn run_with(args: &SortArgs, opts: RunOpts) -> Result<RunReport> {
    CameraTz::parse(&args.camera_tz)?; // a typo should stop the run before any work
    let images = find_images(&args.inputs, &args.out);
    if images.is_empty() {
        bail!("no images found in {:?}", args.inputs);
    }
    let sites = by_site(images);
    if sites.len() > 1 && !args.per_site {
        let names: Vec<String> = sites.iter().map(|(s, _)| s.map_or("unknown".into(), |n| format!("Site {n}"))).collect();
        eprintln!(
            "error: inputs span {} camera sites ({}). Events are one camera's timeline, so sort one site at a time, \
             or set --per-site (MOOSEVISION_PER_SITE=true) to write <out>/<Site N>/ for each.",
            sites.len(),
            names.join(", ")
        );
        return Ok(RunReport { code: 2, ..Default::default() });
    }
    let mut report = RunReport::default();
    let mut engine: Option<Engine> = None;
    let n_sites = sites.len();
    for (n, (site, imgs)) in sites.into_iter().enumerate() {
        let (out, labels) = site_dirs(args, site);
        eprintln!("== {} photos -> {}", imgs.len(), out.display());
        let where_ = match (n_sites, site) {
            (1, _) => String::new(),
            (_, Some(s)) => format!("Site {s} ({} of {n_sites}): ", n + 1),
            (_, None) => format!("photos outside a site folder ({} of {n_sites}): ", n + 1),
        };
        let r = sort_photos(args, &imgs, &out, labels, &mut engine, opts, &where_)?;
        report.code |= r.code;
        report.skipped += r.skipped;
        report.summaries.extend(r.summaries);
    }
    Ok(report)
}

/// `--export` for one output folder (see `export.rs`); `dest` empty = in place.
pub fn export_site(args: &SortArgs, out_dir: &Path, dest: &str) -> Result<crate::export::ExportReport> {
    let dest = (!dest.is_empty())
        .then(|| if args.per_site { Path::new(dest).join(out_dir.file_name().unwrap_or_default()) } else { PathBuf::from(dest) });
    let folder = dest.clone().unwrap_or_else(|| out_dir.to_path_buf());
    let zip = args.zip.as_ref().map(|z| {
        if z.is_empty() || args.per_site {
            PathBuf::from(format!("{}.zip", folder.display()))
        } else {
            PathBuf::from(z)
        }
    });
    crate::export::export(out_dir, dest.as_deref(), zip.as_deref())
}

/// What the rules make of the model results and a person's labels.
pub struct Decided {
    pub labels: HashMap<PathBuf, PhotoLabels>,
    pub events: Vec<crate::rules::Event>,
    pub carried: usize,
    pub from_event: usize,
}

/// Labels → smoothing, carry-over, events and event consensus. `photos`: the timeline, in time order.
/// A person's labels (`manual`) replace the model's, and no rule changes them.
pub fn decide(photos: &[(PathBuf, NaiveDateTime)], raws: &HashMap<PathBuf, (Value, bool)>, manual: &HashMap<PathBuf, Vec<String>>, args: &SortArgs) -> Decided {
    let mut labels: HashMap<PathBuf, PhotoLabels> =
        raws.iter().map(|(p, (raw, cached))| (p.clone(), labels_from_raw(p, raw, &args.label, *cached))).collect();
    for (p, m) in manual {
        match labels.get_mut(p) {
            Some(l) => l.set_manual(m.clone()),
            None => {
                labels.insert(p.clone(), PhotoLabels::from_manual(p.clone(), m.clone()));
            }
        }
    }
    if args.smooth {
        smooth(&mut labels, photos);
    }
    let carried = carry_moose(&mut labels, photos, args.label.carry_moose_secs);
    let grouped = |labels: &HashMap<PathBuf, PhotoLabels>| -> Vec<(PathBuf, NaiveDateTime, Vec<String>)> {
        photos
            .iter()
            .filter_map(|(p, t)| labels.get(p).map(|l| (p.clone(), *t, if l.has_animal() { l.keywords() } else { vec![] })))
            .collect()
    };
    let mut events = group_events(&grouped(&labels));
    let from_event = fill_from_events(&mut labels, &events, args.label.event_moose_min);
    if from_event > 0 {
        events = group_events(&grouped(&labels));
    }
    Decided { labels, events, carried, from_event }
}

/// ONNX Runtime's environment: one per process, made on first use and kept, since the review
/// app's backend may sort many times.
pub fn ort_env() -> Result<ort::environment::Environment> {
    static ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let mut env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    if env.is_none() {
        *env = Some(ort::init().with_name("moosevision").build()?);
    }
    Ok(env.clone().expect("just made"))
}

/// Models, loaded once on first use (a fully cached run never loads them).
struct Engine {
    detector: MegaDetector,
    species: BioClip,
    /// where the models run, e.g. "GPU: GPU via OpenVINO", or "CPU (OpenVINO failed to load: …)"
    desc: String,
    /// the planned GPU engine couldn't be used, so the CPU runs the models
    fell_back: bool,
}

impl Engine {
    fn load(args: &SortArgs, manifest: &Manifest, candidates: &[String]) -> Result<Engine> {
        let mut plan = gpu::plan(&args.engine.providers, &args.engine.gpu, &gpu::list_adapters()).map_err(anyhow::Error::msg)?;
        plan.cache_dir = args.engine.openvino_cache.clone();
        plan.precision = args.engine.openvino_precision.clone();
        let env = ort_env()?;
        let (detector, desc) = MegaDetector::new(&env, &args.engine.models, &manifest.megadetector, &plan, args.label.detection_threshold)?;
        let (species, desc2) = BioClip::new(&env, &args.engine.models, &manifest.bioclip, &plan)?;
        species.check_candidates(candidates)?;
        eprintln!("Running on {desc}");
        if desc2 != desc {
            eprintln!("Species model running on {desc2}");
        }
        // make_session says "CPU (<engine> failed to load: …)" when it had to fall back
        let fell_back = plan.provider != gpu::Provider::Cpu && (desc.starts_with("CPU (") || desc2.starts_with("CPU ("));
        let desc = if desc2 == desc { desc } else { format!("{desc}; species model: {desc2}") };
        Ok(Engine { detector, species, desc, fell_back })
    }
}

/// One photo, read and prepared by a worker thread.
struct Prepared {
    path: PathBuf,
    key: (String, u64, i128),
    sha: String,
    image: RgbImage,
    letterboxed: Letterboxed,
}

fn prepare(path: &Path, info_bar: f64, size: u32, stride: u32) -> Result<Prepared> {
    let key = file_key(path)?;
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let sha = sha256_hex(&bytes);
    let image = decode(&bytes, info_bar)?;
    let letterboxed = letterbox(&image, size, stride)?;
    Ok(Prepared { path: path.to_path_buf(), key, sha, image, letterboxed })
}

fn round4(x: f64) -> f64 {
    (x * 1e4).round_ties_even() / 1e4
}

fn label_one(engine: &mut Engine, p: &Prepared, candidates: &[String], pad: f64, max_side: u32) -> Result<Value> {
    let (w, h) = p.image.dimensions();
    let dets = engine.detector.detect(&p.letterboxed, w, h)?;
    let animals: Vec<usize> = (0..dets.len()).filter(|&i| dets[i].label == "animal").collect();
    let crops: Vec<RgbImage> = animals.iter().map(|&i| crop(&p.image, &dets[i].bbox, pad, max_side)).collect::<Result<_>>()?;
    let scores = engine.species.classify(&crops, candidates)?;
    let mut scores = scores.into_iter();
    let detections: Vec<Value> = dets
        .iter()
        .map(|d| {
            let mut v = json!({
                "label": d.label,
                "confidence": round4(d.confidence as f64),
                "box": d.bbox.iter().map(|x| round4(*x)).collect::<Vec<_>>(),
            });
            if d.label == "animal" {
                let s = scores.next().unwrap_or_default();
                let map: serde_json::Map<String, Value> = candidates.iter().zip(s).map(|(c, p)| (c.clone(), json!(round4(p as f64)))).collect();
                v["species"] = Value::Object(map);
            }
            v
        })
        .collect();
    Ok(json!({ "detections": detections }))
}

#[allow(clippy::too_many_arguments)]
fn sort_photos(args: &SortArgs, images: &[PathBuf], out_dir: &Path, labels_path: Option<PathBuf>, engine: &mut Option<Engine>, opts: RunOpts, where_: &str) -> Result<RunReport> {
    let tracker = opts.track;
    let phase = |what: &str, total: usize| {
        if let Some(t) = tracker {
            t.start(format!("{where_}{what}"), total);
        }
    };
    let tick = || {
        if let Some(t) = tracker {
            t.tick();
        }
    };
    let problem = |line: String| {
        eprintln!("{line}");
        if let Some(t) = tracker {
            t.note(line);
        }
    };
    let stop_asked = || tracker.is_some_and(Tracker::stopping);
    if stop_asked() {
        bail!(STOPPED);
    }
    // capture times (EXIF), in parallel
    phase("reading capture times", images.len());
    let threads = if args.threads > 0 { args.threads } else { std::thread::available_parallelism().map_or(4, |n| n.get()) };
    let times: Vec<Option<NaiveDateTime>> = parallel_map(images, threads, |p| {
        let t = capture_time(p);
        tick();
        t
    });
    let mut photos: Vec<(PathBuf, NaiveDateTime)> = Vec::new();
    let mut missing = 0usize;
    for (p, t) in images.iter().zip(times) {
        match t {
            Some(t) => photos.push((p.clone(), t)),
            None => {
                problem(format!("ERROR  {}: cannot read capture time", p.display()));
                missing += 1;
            }
        }
    }
    photos.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.to_string_lossy().cmp(&b.0.to_string_lossy())));

    let manifest = Manifest::load(&args.engine.models)?;
    let candidates = species_candidates(&args.label.distractors);
    let store_path = labels_path.unwrap_or_else(|| out_dir.join("labels.jsonl"));
    let tz = CameraTz::parse(&args.camera_tz)?;
    let mut store = LabelStore::open(store_path, model_name(&manifest), fingerprint(&manifest, &args.label), tz)?;

    // what is already labelled
    let mut raws: HashMap<PathBuf, (Value, bool)> = HashMap::new();
    let mut manual: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut shas: HashMap<PathBuf, (String, (String, u64, i128))> = HashMap::new();
    let mut todo: Vec<PathBuf> = Vec::new();
    // A model result, or a person's labels (then the models needn't run: those labels win).
    let known = |store: &LabelStore, p: &PathBuf, sha: &str, raws: &mut HashMap<PathBuf, (Value, bool)>, manual: &mut HashMap<PathBuf, Vec<String>>| {
        if let Some(raw) = store.raw(sha) {
            raws.insert(p.clone(), (raw.clone(), true));
        }
        if let Some(m) = store.manual(sha) {
            manual.insert(p.clone(), m);
        }
        raws.contains_key(p) || manual.contains_key(p)
    };
    phase("checking what's labelled already", photos.len());
    for (p, _) in &photos {
        let key = file_key(p)?;
        tick();
        match store.known_sha(&key).cloned() {
            Some(sha) if known(&store, p, &sha, &mut raws, &mut manual) => {
                shas.insert(p.clone(), (sha, key));
            }
            _ => todo.push(p.clone()),
        }
    }

    let mut failed = 0usize;
    let mut skipped = 0usize;
    if !opts.allow_models {
        // Same content under a new name is still recognised; anything else waits for a real sort.
        for p in std::mem::take(&mut todo) {
            let key = file_key(&p)?;
            let sha = sha256_hex(&std::fs::read(&p).with_context(|| format!("reading {}", p.display()))?);
            if known(&store, &p, &sha, &mut raws, &mut manual) {
                store.remember(key.clone(), sha.clone());
                shas.insert(p, (sha, key));
            } else {
                skipped += 1;
            }
        }
        if skipped > 0 {
            eprintln!("{skipped} photo(s) have no model result yet and were left out; run `moosevision sort` to label them");
        }
    }
    if !todo.is_empty() {
        if engine.is_none() {
            phase("loading the models", 0);
            let e = Engine::load(args, &manifest, &candidates)?;
            if e.fell_back {
                problem(format!("WARNING  the GPU couldn't be used, so the models run on the CPU (much slower): {}", e.desc));
            }
            *engine = Some(e);
        }
        let on = engine.as_ref().map_or(String::new(), |e| if e.fell_back { " on the CPU (GPU unavailable)".to_string() } else { format!(" on {}", e.desc) });
        phase(&format!("running the models{on}"), todo.len());
        let eng = engine.as_mut().expect("just loaded");
        let (size, stride) = (eng.detector.image_size(), eng.detector.stride());
        let next = AtomicUsize::new(0);
        let (tx, rx) = mpsc::sync_channel::<(PathBuf, Result<Prepared>)>(threads * 2);
        let started = Instant::now();
        let mut last_report = Instant::now();
        std::thread::scope(|scope| -> Result<()> {
            for _ in 0..threads {
                let tx = tx.clone();
                let (todo, next) = (&todo, &next);
                let info_bar = args.label.info_bar_fraction;
                scope.spawn(move || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(p) = todo.get(i) else { break };
                        if tx.send((p.clone(), prepare(p, info_bar, size, stride))).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            for (done, (path, prepared)) in rx.into_iter().enumerate() {
                // stopping drops the queue, so the readers stop too; what's labelled is in the store
                if stop_asked() {
                    break;
                }
                let outcome = prepared.and_then(|pr| {
                    if let Some(raw) = store.raw(&pr.sha).cloned() {
                        return Ok((pr, Some(raw), true)); // same content seen under another name
                    }
                    if store.manual(&pr.sha).is_some() {
                        return Ok((pr, None, true)); // a person labelled this content
                    }
                    let raw = label_one(eng, &pr, &candidates, args.label.crop_pad, args.label.crop_max_side)?;
                    Ok((pr, Some(raw), false))
                });
                match outcome {
                    Ok((pr, raw, cached)) => {
                        if let (false, false, Some(raw)) = (args.dry_run, cached, &raw) {
                            store.append(&pr.key, &pr.sha, raw).with_context(|| format!("saving to {}", store.path.display()))?;
                        }
                        store.remember(pr.key.clone(), pr.sha.clone());
                        if let Some(m) = store.manual(&pr.sha) {
                            manual.insert(pr.path.clone(), m);
                        }
                        shas.insert(pr.path.clone(), (pr.sha, pr.key));
                        if let Some(raw) = raw {
                            raws.insert(pr.path, (raw, cached));
                        }
                    }
                    Err(e) => {
                        problem(format!("ERROR  {}: {e:#}", path.display()));
                        failed += 1;
                    }
                }
                tick();
                if last_report.elapsed().as_secs_f64() > 2.0 || done + 1 == todo.len() {
                    let rate = (done + 1) as f64 / started.elapsed().as_secs_f64();
                    let eta = (todo.len() - done - 1) as f64 / rate.max(1e-9);
                    eprint!("\rlabel: {}/{} ({rate:.1} photos/s, {:02}:{:02}:{:02} left)   ", done + 1, todo.len(),
                        (eta / 3600.0) as u64, (eta / 60.0) as u64 % 60, eta as u64 % 60);
                    last_report = Instant::now();
                }
            }
            eprintln!();
            Ok(())
        })?;
        if stop_asked() {
            bail!(STOPPED);
        }
    }

    if args.labels_only {
        let new = todo.len() - failed;
        let line = format!("labelled {new} photo(s), {} already in {}; errors={}", shas.len().saturating_sub(new), store.path.display(), failed + missing);
        eprintln!("{line}");
        return Ok(RunReport { code: u8::from(failed + missing > 0), summaries: vec![line], skipped });
    }

    let Decided { labels, events, carried, from_event } = decide(&photos, &raws, &manual, args);
    // What moosevision alone decided, written next to the final labels for reference.
    let model_only = (!manual.is_empty()).then(|| decide(&photos, &raws, &HashMap::new(), args).labels);
    let event_of: HashMap<&PathBuf, &crate::rules::Event> = events.iter().flat_map(|e| e.photos.iter().map(move |p| (p, e))).collect();
    let unsure: Vec<&PathBuf> = photos.iter().map(|(p, _)| p).filter(|p| labels.get(*p).is_some_and(|l| l.keywords() == [UNIDENTIFIED])).collect();

    for (p, _) in &photos {
        let Some(l) = labels.get(p) else { continue };
        let folder = event_of.get(p).map_or("(no event)".into(), |e| e.folder());
        let mut note = if l.smoothed.is_empty() { String::new() } else { format!("  (smoothed: {} in neighbouring frame)", l.smoothed.join(",")) };
        if !l.carried.is_empty() {
            note.push_str(&format!("  (carried: {} from previous photo)", l.carried.join(",")));
        }
        if !l.from_event.is_empty() {
            note.push_str(&format!("  (from event: {})", l.from_event.join(",")));
        }
        if opts.verbose {
            let how = if l.manual.is_some() { "manual" } else if l.cached { "cached" } else { "model" };
            println!("{folder:<40} {:<18} {how:<6} {}{note}", l.keywords().join(","), p.display());
        }
    }

    if !args.dry_run {
        phase("placing photos in event folders", 0);
        std::fs::create_dir_all(out_dir).with_context(|| format!("making {}", out_dir.display()))?;
        store.save(&labels, &shas)?;
        let mut placer = Placer::new(out_dir, &args.link_mode)?;
        for e in &events {
            for p in &e.photos {
                placer.place(&out_dir.join(e.folder()), p)?;
            }
        }
        for p in &unsure {
            placer.place(&out_dir.join(UNSURE_DIR), p)?;
        }
        let resolved: HashSet<PathBuf> = labels.keys().map(|p| crate::store::resolved(p)).collect();
        let pruned = placer.finish(&resolved)?;
        if pruned > 0 {
            eprintln!("removed {pruned} photo link(s) left from an earlier run in folders that no longer apply");
        }
        if !placer.used.is_empty() {
            let used: Vec<String> = placer.used.iter().map(|(how, n)| format!("{n} {how}")).collect();
            eprintln!("placed photos as: {}", used.join(", "));
        }
        let unsure_set: HashSet<&PathBuf> = unsure.iter().copied().collect();
        let mut results = String::new();
        for (p, taken) in &photos {
            let Some(l) = labels.get(p) else { continue };
            let e = event_of.get(p);
            let model_labels = match &model_only {
                Some(m) => m.get(p).map(PhotoLabels::keywords),
                None => Some(l.keywords()),
            };
            results.push_str(&serde_json::to_string(&json!({
                "path": p.to_string_lossy(), "taken": tz.stamp(taken),
                "event_folder": e.map(|e| e.folder()), "event": e.map(|e| e.name()),
                "labels": l.keywords(), "source": if l.manual.is_some() { "manual" } else { "moosevision" }, "model_labels": model_labels,
                "unsure": unsure_set.contains(p), "probabilities": l.probabilities,
                "smoothed": l.smoothed, "carried": l.carried, "from_event": l.from_event, "cached": l.cached, "identify": "moosevision", "model": store.model(),
                "input_tokens": Value::Null,
            }))?);
            results.push('\n');
        }
        std::fs::write(out_dir.join("results.jsonl"), results)?;
        write_events_csv(out_dir, &events, &labels, &tz)?;
        if let Some(dest) = &args.export {
            let r = export_site(args, out_dir, dest)?;
            eprintln!("exported {} photo(s) with their labels to {}{}", r.tagged, r.folder.display(), r.zip.as_ref().map_or(String::new(), |z| format!(", zipped to {}", z.display())));
            for p in &r.plain {
                eprintln!("warning: copied without keywords: {p}");
            }
        }
    }

    let count = |t: &str| events.iter().filter(|e| e.kind() == t).count();
    let line = format!(
        "{} event(s) (moose={} mixed={} other={})  photos in events={}  unsure={}  no animal (dropped)={}  manual={}  smoothed={}  carried={}  from event={}  errors={}",
        events.len(), count("moose"), count("mixed"), count("other"), event_of.len(), unsure.len(),
        labels.values().filter(|l| !l.has_animal()).count(), manual.len(), labels.values().filter(|l| !l.smoothed.is_empty()).count(), carried, from_event, failed + missing
    );
    eprintln!("\n{line}");
    if failed > 0 {
        eprintln!("{failed} photo(s) weren't labelled, so events around them may be split. Run again to retry them; labelled photos come from the label store.");
    }
    Ok(RunReport { code: u8::from(failed + missing > 0), summaries: vec![format!("{}: {line}", out_dir.display())], skipped })
}

pub fn parallel_map<T: Sync, R: Send + Default + Clone>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut out = vec![R::default(); items.len()];
    let chunk = items.len().div_ceil(threads.max(1)).max(1);
    std::thread::scope(|s| {
        for (src, dst) in items.chunks(chunk).zip(out.chunks_mut(chunk)) {
            let f = &f;
            s.spawn(move || {
                for (i, item) in src.iter().enumerate() {
                    dst[i] = f(item);
                }
            });
        }
    });
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        l: crate::config::LabelArgs,
    }

    pub fn label_args() -> crate::config::LabelArgs {
        T::parse_from(["t"]).l
    }

    /// The review app's backend sorts many times in one process.
    #[test]
    fn one_ort_environment_reused() {
        ort_env().unwrap();
        ort_env().unwrap();
    }

    #[test]
    fn sites() {
        assert_eq!(site_of(Path::new("/a/Site 17/x/1.JPG")), Some(17));
        assert_eq!(site_of(Path::new("/a/site3/1.JPG")), Some(3));
        assert_eq!(site_of(Path::new("/a/Sites/1.JPG")), None);
    }
}
