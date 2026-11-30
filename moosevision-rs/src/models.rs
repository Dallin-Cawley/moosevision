//! The two ONNX models (exported by the Python tool's `moosevision onnx-export`):
//! MegaDetector (finds animals/people/vehicles) and BioCLIP's image tower (names species).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use image::RgbImage;
use indexmap::IndexMap;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;
use serde::Deserialize;

use crate::gpu::{Plan, Provider};
use crate::imaging::{BoxN, Letterboxed, clip_preprocess, pyround};

#[derive(Debug, Clone, Deserialize)]
pub struct MegaDetectorMeta {
    pub file: String,
    #[serde(default = "default_md_version")]
    pub version: String,
    pub image_size: u32,
    pub stride: u32,
    pub iou_threshold: f32,
    pub categories: HashMap<String, String>,
}

fn default_md_version() -> String {
    "MDV5A".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct BioClipMeta {
    pub file: String,
    pub model: String,
    pub image_size: u32,
    pub mean: [f32; 3],
    pub std: [f32; 3],
    pub prompt_templates: Vec<String>,
    pub prompts: IndexMap<String, String>,
    pub logit_scale: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub megadetector: MegaDetectorMeta,
    pub bioclip: BioClipMeta,
}

impl Manifest {
    pub fn load(dir: &Path) -> Result<Manifest> {
        let path = dir.join("manifest.json");
        let text = std::fs::read_to_string(&path).with_context(|| {
            format!("{} not found: copy the models folder here, or set MOOSEVISION_MODELS", path.display())
        })?;
        serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }
}

#[derive(Debug, Clone)]
pub struct Detection {
    pub label: String,
    pub confidence: f32,
    pub bbox: BoxN,
}

/// Creates a session on the planned engine; falls back to the CPU (and says so) if it fails to load.
pub fn make_session(env: &Environment, path: &Path, plan: &Plan) -> Result<(Session, String)> {
    let build = |gpu: bool| -> Result<Session> {
        let mut b = Session::builder(env)?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|e| anyhow!("{e}"))?;
        if gpu {
            if plan.provider == Provider::DirectML {
                b = b.with_memory_pattern(false).map_err(|e| anyhow!("{e}"))?;
                b = b.with_parallel_execution(false).map_err(|e| anyhow!("{e}"))?;
            }
            if let Some(ep) = execution_provider(plan) {
                b = b.with_execution_providers([ep.error_on_failure()]).map_err(|e| anyhow!("{e}"))?;
            }
        }
        b.commit_from_file(path).with_context(|| format!("loading {}", path.display()))
    };
    if plan.provider == Provider::Cpu {
        return Ok((build(false)?, plan.description.clone()));
    }
    match build(true) {
        Ok(s) => Ok((s, plan.description.clone())),
        Err(e) => Ok((build(false)?, format!("CPU ({} failed to load: {e:#})", plan.provider.name()))),
    }
}

fn execution_provider(plan: &Plan) -> Option<ort::ep::ExecutionProviderDispatch> {
    let _dev = plan.device_id;
    match plan.provider {
        #[cfg(feature = "directml")]
        Provider::DirectML => Some(ort::ep::DirectML::default().with_device_id(_dev).build()),
        #[cfg(feature = "cuda")]
        Provider::Cuda => Some(ort::ep::CUDA::default().with_device_id(_dev).build()),
        #[cfg(feature = "migraphx")]
        Provider::MiGraphX => Some(ort::ep::MIGraphX::default().with_device_id(_dev).build()),
        #[cfg(feature = "openvino")]
        Provider::OpenVino => {
            let mut ov = ort::ep::OpenVINO::default().with_device_type(&plan.device);
            if let Some(dir) = &plan.cache_dir {
                ov = ov.with_cache_dir(dir.display());
            }
            if !plan.precision.is_empty() && !plan.device.starts_with("CPU") {
                ov = ov.with_precision(&plan.precision);
            }
            Some(ov.build())
        }
        _ => None,
    }
}

pub struct MegaDetector {
    session: Session,
    meta: MegaDetectorMeta,
    conf_threshold: f32,
}

impl MegaDetector {
    pub fn new(env: &Environment, dir: &Path, meta: &MegaDetectorMeta, plan: &Plan, conf_threshold: f64) -> Result<(Self, String)> {
        let (session, desc) = make_session(env, &dir.join(&meta.file), plan)?;
        Ok((MegaDetector { session, meta: meta.clone(), conf_threshold: conf_threshold as f32 }, desc))
    }

    pub fn image_size(&self) -> u32 {
        self.meta.image_size
    }

    pub fn stride(&self) -> u32 {
        self.meta.stride
    }

    /// `lb` is the letterboxed (orig_w × orig_h) image.
    pub fn detect(&mut self, lb: &Letterboxed, orig_w: u32, orig_h: u32) -> Result<Vec<Detection>> {
        let input = TensorRef::from_array_view(([1usize, 3, lb.height, lb.width], lb.chw.as_slice()))?;
        let outputs = self.session.run(ort::inputs!["images" => input])?;
        let (shape, pred) = outputs["pred"].try_extract_tensor::<f32>()?;
        let cols = *shape.last().context("prediction shape")? as usize;
        if cols < 6 {
            bail!("unexpected MegaDetector output shape {shape:?}");
        }
        // like yolov5 scale_coords (classic mode): gain and padding recomputed from the shapes
        let (h, w) = (orig_h as f64, orig_w as f64);
        let ratio = (lb.height as f64 / h).min(lb.width as f64 / w);
        let pad = ((lb.width as f64 - w * ratio) / 2.0, (lb.height as f64 - h * ratio) / 2.0);
        Ok(postprocess(pred, cols, self.conf_threshold, self.meta.iou_threshold, ratio, pad, orig_w, orig_h, &self.meta.categories))
    }
}

/// Rows `[cx, cy, w, h, obj, c0, c1, ...]` in letterbox pixels → detections normalized to the original.
#[allow(clippy::too_many_arguments)]
pub fn postprocess(
    pred: &[f32], cols: usize, conf_thres: f32, iou: f32, ratio: f64, pad: (f64, f64), orig_w: u32, orig_h: u32,
    categories: &HashMap<String, String>,
) -> Vec<Detection> {
    // (score, class, xyxy)
    let mut cands: Vec<(f32, usize, [f32; 4])> = Vec::new();
    for row in pred.chunks_exact(cols) {
        let obj = row[4];
        if obj <= conf_thres {
            continue;
        }
        let (cls, best) = row[5..].iter().enumerate().fold((0usize, f32::MIN), |b, (i, &c)| if c * obj > b.1 { (i, c * obj) } else { b });
        if best <= conf_thres {
            continue;
        }
        let (cx, cy, bw, bh) = (row[0], row[1], row[2], row[3]);
        cands.push((best, cls, [cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy + bh / 2.0]));
    }
    let mut kept: Vec<(f32, usize, [f32; 4])> = Vec::new();
    let mut classes: Vec<usize> = cands.iter().map(|c| c.1).collect();
    classes.sort_unstable();
    classes.dedup();
    for c in classes {
        let mut group: Vec<&(f32, usize, [f32; 4])> = cands.iter().filter(|d| d.1 == c).collect();
        group.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut chosen: Vec<&(f32, usize, [f32; 4])> = Vec::new();
        for d in group {
            if chosen.iter().all(|k| iou_of(&k.2, &d.2) <= iou) {
                chosen.push(d);
            }
        }
        kept.extend(chosen.into_iter().cloned());
    }
    kept.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (w, h) = (orig_w as f64, orig_h as f64);
    kept.into_iter()
        .map(|(score, c, b)| {
            let fx = |v: f32| pyround((v as f64 - pad.0) / ratio).clamp(0.0, w);
            let fy = |v: f32| pyround((v as f64 - pad.1) / ratio).clamp(0.0, h);
            Detection {
                label: categories.get(&c.to_string()).cloned().unwrap_or_else(|| c.to_string()),
                confidence: score,
                bbox: [fx(b[0]) / w, fy(b[1]) / h, fx(b[2]) / w, fy(b[3]) / h],
            }
        })
        .collect()
}

fn iou_of(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let iw = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let ih = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = iw * ih;
    let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    inter / (area(a) + area(b) - inter + 1e-9)
}

pub struct BioClip {
    session: Session,
    meta: BioClipMeta,
    text: HashMap<String, Vec<f32>>,
}

#[derive(Deserialize)]
struct TextEmbeddings {
    names: Vec<String>,
    x: Vec<Vec<f32>>,
}

impl BioClip {
    pub fn new(env: &Environment, dir: &Path, meta: &BioClipMeta, plan: &Plan) -> Result<(Self, String)> {
        let (session, desc) = make_session(env, &dir.join(&meta.file), plan)?;
        let path = dir.join("text-embeddings.json");
        let t: TextEmbeddings = serde_json::from_str(&std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?)?;
        Ok((BioClip { session, meta: meta.clone(), text: t.names.into_iter().zip(t.x).collect() }, desc))
    }

    pub fn check_candidates(&self, candidates: &[String]) -> Result<()> {
        let missing: Vec<&String> = candidates.iter().filter(|c| !self.text.contains_key(*c)).collect();
        if !missing.is_empty() {
            bail!("no text embedding for {missing:?}: re-export the models with these species (Python: moosevision onnx-export)");
        }
        Ok(())
    }

    /// Softmax over `candidates` for each crop, in candidate order.
    pub fn classify(&mut self, crops: &[RgbImage], candidates: &[String]) -> Result<Vec<Vec<f32>>> {
        if crops.is_empty() {
            return Ok(vec![]);
        }
        let s = self.meta.image_size as usize;
        let mut batch = Vec::with_capacity(crops.len() * 3 * s * s);
        for c in crops {
            batch.extend(clip_preprocess(c, self.meta.image_size, &self.meta.mean, &self.meta.std)?);
        }
        let input = TensorRef::from_array_view(([crops.len(), 3, s, s], batch.as_slice()))?;
        let outputs = self.session.run(ort::inputs!["pixels" => input])?;
        let (shape, emb) = outputs["embedding"].try_extract_tensor::<f32>()?;
        let dim = *shape.last().context("embedding shape")? as usize;
        let text: Vec<&Vec<f32>> = candidates.iter().map(|c| &self.text[c]).collect();
        Ok(emb
            .chunks_exact(dim)
            .map(|e| {
                let logits: Vec<f32> = text.iter().map(|t| self.meta.logit_scale * e.iter().zip(t.iter()).map(|(a, b)| a * b).sum::<f32>()).collect();
                let max = logits.iter().cloned().fold(f32::MIN, f32::max);
                let exps: Vec<f32> = logits.iter().map(|l| (l - max).exp()).collect();
                let sum: f32 = exps.iter().sum();
                exps.into_iter().map(|x| x / sum).collect()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postprocess_maps_back_and_filters() {
        let cats: HashMap<String, String> = [("0", "animal"), ("1", "person"), ("2", "vehicle")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let pred = [640.0, 352.0, 160.0, 80.0, 0.9, 0.95, 0.01, 0.01, 640.0, 352.0, 160.0, 80.0, 0.1, 0.95, 0.01, 0.01];
        let d = postprocess(&pred, 8, 0.2, 0.45, 0.8, (0.0, 13.6), 1600, 846, &cats);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].label, "animal");
        assert!((d[0].confidence - 0.855).abs() < 1e-6);
        assert!((d[0].bbox[0] - 700.0 / 1600.0).abs() < 1e-9 && (d[0].bbox[2] - 900.0 / 1600.0).abs() < 1e-9);
        assert!((d[0].bbox[1] - pyround((312.0 - 13.6) / 0.8) / 846.0).abs() < 1e-9);
    }

    #[test]
    fn nms_keeps_best_of_overlapping() {
        let cats: HashMap<String, String> = [("0".to_string(), "animal".to_string())].into_iter().collect();
        // two overlapping boxes and one apart, class 0, single class column
        let pred = [5.0, 5.0, 10.0, 10.0, 0.9, 1.0, 5.5, 5.5, 9.0, 9.0, 0.8, 1.0, 25.0, 25.0, 10.0, 10.0, 0.7, 1.0];
        let d = postprocess(&pred, 6, 0.2, 0.45, 1.0, (0.0, 0.0), 100, 100, &cats);
        assert_eq!(d.len(), 2);
    }
}
