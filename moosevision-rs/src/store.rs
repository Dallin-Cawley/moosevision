//! `labels.jsonl`: the label store and cache, keyed by the SHA-256 of each photo's bytes.
//! Same record format as the Python tool, so either one reuses the other's results.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::camtz::CameraTz;
use crate::rules::PhotoLabels;

pub struct LabelStore {
    pub path: PathBuf,
    model: String,
    fingerprint: String,
    by_sha: IndexMap<String, Value>,
    sha_cache: HashMap<(String, u64, i128), String>,
    tz: CameraTz,
}

/// Absolute path without Windows' `\\?\` prefix, as Python's `Path.resolve()` prints it.
pub fn resolved(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

pub fn file_key(p: &Path) -> Result<(String, u64, i128)> {
    let r = resolved(p);
    let md = fs::metadata(&r).with_context(|| format!("reading {}", r.display()))?;
    let mtime_ns = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128);
    Ok((r.to_string_lossy().into_owned(), md.len(), mtime_ns))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl LabelStore {
    pub fn open(path: PathBuf, model: String, fingerprint: String, tz: CameraTz) -> Result<LabelStore> {
        let mut by_sha = IndexMap::new();
        let mut sha_cache = HashMap::new();
        if path.exists() {
            for (n, line) in fs::read_to_string(&path)?.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let e: Value = serde_json::from_str(line).with_context(|| format!("{} line {}", path.display(), n + 1))?;
                let Some(sha) = e.get("sha256").and_then(Value::as_str).map(String::from) else { continue };
                if let (Some(p), Some(size), Some(mt)) = (e.get("path").and_then(Value::as_str), e.get("size").and_then(Value::as_u64), e.get("mtime_ns").and_then(Value::as_i64)) {
                    sha_cache.insert((p.to_string(), size, mt as i128), sha.clone());
                }
                by_sha.insert(sha, e);
            }
        }
        Ok(LabelStore { path, model, fingerprint, by_sha, sha_cache, tz })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// The photo's SHA-256 if already known from an earlier run (unchanged path, size and time).
    pub fn known_sha(&self, key: &(String, u64, i128)) -> Option<&String> {
        self.sha_cache.get(key)
    }

    /// Cached model output for this content, if made by the current models and settings.
    pub fn raw(&self, sha: &str) -> Option<&Value> {
        let e = self.by_sha.get(sha)?;
        (e.get("model").and_then(Value::as_str) == Some(&self.model) && e.get("questions").and_then(Value::as_str) == Some(&self.fingerprint))
            .then(|| e.get("raw"))
            .flatten()
            .filter(|r| !r.is_null())
    }

    fn entry(&self, key: &(String, u64, i128), sha: &str, raw: &Value, labels: Option<&PhotoLabels>) -> Value {
        let mut e = json!({
            "sha256": sha, "path": key.0, "size": key.1, "mtime_ns": key.2,
            "model": self.model, "questions": self.fingerprint, "raw": raw,
            "probabilities": labels.map(|l| l.probabilities.clone()),
            "labels": labels.map(|l| l.keywords()),
            "time": self.tz.now(),
        });
        // A person's labels outlive any re-run of the models or change of settings.
        if let Some(m) = self.by_sha.get(sha).and_then(|old| old.get("manual")).filter(|m| !m.is_null()).cloned() {
            e["labels"] = m["labels"].clone();
            e["manual"] = m;
        }
        e
    }

    /// The labels a person gave this content, if any.
    pub fn manual(&self, sha: &str) -> Option<Vec<String>> {
        let m = self.by_sha.get(sha)?.get("manual")?.get("labels")?.as_array()?;
        Some(m.iter().filter_map(Value::as_str).map(String::from).collect())
    }

    /// Every label any person has given, for the label choices.
    pub fn manual_labels_in_use(&self) -> impl Iterator<Item = String> + '_ {
        self.by_sha.keys().filter_map(|sha| self.manual(sha)).flatten()
    }

    /// Set (`Some`) or remove (`None`) a person's labels for this content, and save the store.
    pub fn set_manual(&mut self, key: &(String, u64, i128), sha: &str, labels: Option<Vec<String>>) -> Result<()> {
        self.put_manual(key, sha, labels);
        self.flush()
    }

    /// `set_manual` without saving, for changing many photos at once; then `flush()`.
    /// A photo the models never saw gets an entry of its own (`"raw": null`, no model).
    pub fn put_manual(&mut self, key: &(String, u64, i128), sha: &str, labels: Option<Vec<String>>) {
        let now = self.tz.now();
        match (self.by_sha.get_mut(sha), labels) {
            (Some(e), Some(l)) => {
                e["manual"] = json!({"labels": l, "time": now});
                e["labels"] = json!(l);
            }
            (Some(e), None) => {
                if let Some(o) = e.as_object_mut() {
                    o.remove("manual");
                    o.insert("labels".into(), Value::Null); // the next sort writes the model's labels again
                }
                if e.get("raw").is_none_or(Value::is_null) {
                    self.by_sha.shift_remove(sha);
                }
            }
            (None, Some(l)) => {
                let e = json!({
                    "sha256": sha, "path": key.0, "size": key.1, "mtime_ns": key.2, "raw": null,
                    "labels": l, "manual": {"labels": l, "time": now}, "time": now,
                });
                self.by_sha.insert(sha.to_string(), e);
            }
            (None, None) => return,
        }
        self.remember(key.clone(), sha.to_string());
    }

    pub fn flush(&self) -> Result<()> {
        self.write_all()
    }

    pub fn remember(&mut self, key: (String, u64, i128), sha: String) {
        self.sha_cache.insert(key, sha);
    }

    /// Written as soon as a photo is labelled, so an interrupted run keeps its work.
    pub fn append(&mut self, key: &(String, u64, i128), sha: &str, raw: &Value) -> Result<()> {
        let e = self.entry(key, sha, raw, None);
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut f = OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(&e)?)?;
        self.by_sha.insert(sha.to_string(), e);
        Ok(())
    }

    /// Rewrite with one line per photo, including final (smoothed) labels.
    pub fn save(&mut self, labels: &HashMap<PathBuf, PhotoLabels>, shas: &HashMap<PathBuf, (String, (String, u64, i128))>) -> Result<()> {
        for (photo, lab) in labels {
            let Some((sha, key)) = shas.get(photo) else { continue };
            if let Some(raw) = self.by_sha.get(sha).and_then(|e| e.get("raw")).filter(|r| !r.is_null()).cloned() {
                let e = self.entry(key, sha, &raw, Some(lab));
                self.by_sha.insert(sha.clone(), e);
            }
        }
        self.write_all()
    }

    fn write_all(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("jsonl.part");
        let mut text = String::new();
        for e in self.by_sha.values() {
            text.push_str(&serde_json::to_string(e)?);
            text.push('\n');
        }
        fs::write(&tmp, text)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn store(path: &Path, model: &str) -> LabelStore {
        LabelStore::open(path.to_path_buf(), model.into(), "fp".into(), CameraTz::parse("none").unwrap()).unwrap()
    }

    #[test]
    fn manual_labels_survive_saves_and_model_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("labels.jsonl");
        let key = ("/p/a.jpg".to_string(), 10u64, 5i128);
        let raw = json!({"detections": []});
        let mut s = store(&path, "m1");
        s.append(&key, "aaa", &raw).unwrap();
        s.set_manual(&key, "aaa", Some(vec!["moose".into()])).unwrap();
        // a sort rewrites the entry with the model's labels: the manual ones win
        let pl = crate::labeler::labels_from_raw(Path::new("/p/a.jpg"), &raw, &crate::sort::tests::label_args(), true);
        let labels = HashMap::from([(PathBuf::from("/p/a.jpg"), pl)]);
        let shas = HashMap::from([(PathBuf::from("/p/a.jpg"), ("aaa".to_string(), key.clone()))]);
        s.save(&labels, &shas).unwrap();
        let mut s = store(&path, "m2"); // other models: raw no longer current, manual kept
        assert!(s.raw("aaa").is_none());
        assert_eq!(s.manual("aaa"), Some(vec!["moose".to_string()]));
        s.append(&key, "aaa", &raw).unwrap(); // re-run with the new models
        let s2 = store(&path, "m2");
        assert_eq!(s2.manual("aaa"), Some(vec!["moose".to_string()]));
        assert!(s2.raw("aaa").is_some());
        let line: Value = serde_json::from_str(fs::read_to_string(&path).unwrap().lines().last().unwrap()).unwrap();
        assert_eq!(line["labels"], json!(["moose"]));
        // photo the models never saw; removing its manual label removes the entry
        let key_b = ("/p/b.jpg".to_string(), 11u64, 6i128);
        s.set_manual(&key_b, "bbb", Some(vec!["bobcat".into()])).unwrap();
        let s3 = store(&path, "m2");
        assert_eq!(s3.known_sha(&key_b), Some(&"bbb".to_string()));
        assert!(s3.raw("bbb").is_none());
        s.set_manual(&key_b, "bbb", None).unwrap();
        s.set_manual(&key, "aaa", None).unwrap();
        let s4 = store(&path, "m2");
        assert_eq!((s4.manual("aaa"), s4.known_sha(&key_b)), (None, None));
        assert!(s4.raw("aaa").is_some());
    }
}
