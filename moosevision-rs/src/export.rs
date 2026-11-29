//! `--export` / `--zip` (port of moose-identifier's export): the event folders as real copies,
//! each carrying its labels as XMP keywords (`xmp.rs`). The originals are never changed.
//!
//! - In place (no folder given): every link in an event folder is replaced by a tagged copy.
//! - Into another folder: the same tree, plus `events.csv`, `results.jsonl` and `labels.jsonl`.
//!
//! `unsure/` stays links in both cases. Exporting again re-tags every copy from the original, so
//! after the labels change (and the folders were re-sorted) a new export brings the keywords up to date.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::output::MANIFEST;
use crate::rules::{NO_ANIMAL, UNSURE_DIR};
use crate::store::resolved;
use crate::xmp;

#[derive(Debug, Default, serde::Serialize)]
pub struct ExportReport {
    pub folder: PathBuf,
    /// copies carrying their labels
    pub tagged: usize,
    /// copies left without keywords (they already had XMP of their own), with why
    pub plain: Vec<String>,
    pub zip: Option<PathBuf>,
}

/// Labels per photo (resolved path) from `results.jsonl`.
fn labels_by_photo(out_dir: &Path) -> Result<HashMap<PathBuf, Vec<String>>> {
    let path = out_dir.join("results.jsonl");
    let f = File::open(&path).with_context(|| format!("{} not found: sort first", path.display()))?;
    let mut out = HashMap::new();
    for line in BufReader::new(f).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let r: Value = serde_json::from_str(&line).with_context(|| format!("reading {}", path.display()))?;
        let (Some(p), Some(l)) = (r.get("path").and_then(Value::as_str), r.get("labels").and_then(Value::as_array)) else { continue };
        let labels = l.iter().filter_map(Value::as_str).filter(|x| *x != NO_ANIMAL).map(String::from).collect();
        out.insert(resolved(Path::new(p)), labels);
    }
    Ok(out)
}

fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, at);
}

/// Export one output folder. `dest`: `None` = in place.
pub fn export(out_dir: &Path, dest: Option<&Path>, zip: Option<&Path>) -> Result<ExportReport> {
    let manifest = out_dir.join(MANIFEST);
    let placed: BTreeMap<String, String> = serde_json::from_str(
        &fs::read_to_string(&manifest).with_context(|| format!("{} not found: sort first", manifest.display()))?,
    )?;
    let labels = labels_by_photo(out_dir)?;
    let folder = dest.map_or_else(|| out_dir.to_path_buf(), Path::to_path_buf);
    let in_place = dest.is_none() || resolved(&folder) == resolved(out_dir);
    let mut report = ExportReport { folder: folder.clone(), ..Default::default() };

    for (rel, target) in &placed {
        let target = PathBuf::from(target);
        let at = folder.join(rel);
        if let Some(dir) = at.parent() {
            fs::create_dir_all(dir)?;
        }
        if rel.starts_with(&format!("{UNSURE_DIR}/")) {
            if !in_place && fs::symlink_metadata(&at).is_err() {
                link(&target, &at).or_else(|_| fs::copy(&target, &at).map(|_| ()))?;
            }
            continue;
        }
        let bytes = fs::read(&target).with_context(|| format!("reading {} (for {rel})", target.display()))?;
        let keywords = labels.get(&resolved(&target)).cloned().unwrap_or_default();
        let out_bytes = match xmp::tag(&bytes, &keywords, bytes.len() as u64) {
            Ok(b) => {
                report.tagged += 1;
                b
            }
            Err(e) => {
                report.plain.push(format!("{rel}: {e}"));
                bytes
            }
        };
        let tmp = at.with_file_name(format!(".{}.part", at.file_name().unwrap_or_default().to_string_lossy()));
        {
            let mut f = File::create(&tmp)?;
            f.write_all(&out_bytes)?;
            if let Ok(t) = fs::metadata(&target).and_then(|m| m.modified()) {
                f.set_modified(t)?; // keep the photo's own date for file browsers
            }
        }
        fs::rename(&tmp, &at)?; // replaces the link (or an earlier copy)
    }

    if !in_place {
        for name in ["events.csv", "results.jsonl", "labels.jsonl"] {
            let src = out_dir.join(name);
            if src.exists() {
                fs::copy(&src, folder.join(name))?;
            }
        }
    }
    if let Some(z) = zip {
        zip_dir(&folder, z)?;
        report.zip = Some(z.to_path_buf());
    }
    Ok(report)
}

const STORED: [&str; 3] = ["jpg", "jpeg", "png"];

/// Zip `folder` with every entry under the folder's name. Photos are stored (they're compressed
/// already), text is deflated, and `unsure/` links are kept as links. Hidden files are left out.
pub fn zip_dir(folder: &Path, zip_path: &Path) -> Result<()> {
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let base = folder.file_name().map_or_else(|| "export".to_string(), |n| n.to_string_lossy().into_owned());
    let zip_abs = resolved(zip_path);
    let tmp = zip_path.with_extension("zip.part");
    let mut w = ZipWriter::new(File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?);
    let walker = walkdir::WalkDir::new(folder).sort_by_file_name().min_depth(1).into_iter().filter_entry(|e| !e.file_name().to_string_lossy().starts_with('.'));
    for e in walker {
        let e = e?;
        let rel = e.path().strip_prefix(folder)?.to_string_lossy().replace('\\', "/");
        let name = format!("{base}/{rel}");
        if e.path_is_symlink() {
            let target = fs::read_link(e.path())?;
            if !rel.starts_with(&format!("{UNSURE_DIR}/")) {
                bail!("{} is still a link: export the folder before zipping it", e.path().display());
            }
            if !e.path().exists() {
                bail!("{} points at {}, which doesn't exist", e.path().display(), target.display());
            }
            w.add_symlink(name, target.to_string_lossy(), SimpleFileOptions::default())?;
            continue;
        }
        if e.file_type().is_dir() || resolved(e.path()) == zip_abs || e.path() == tmp {
            continue;
        }
        let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        let method = if STORED.contains(&ext.as_str()) { CompressionMethod::Stored } else { CompressionMethod::Deflated };
        w.start_file(name, SimpleFileOptions::default().compression_method(method).large_file(true))?;
        std::io::copy(&mut File::open(e.path())?, &mut w)?;
    }
    w.finish()?;
    fs::rename(&tmp, zip_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_tagged_copies_and_keeps_originals() {
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        let out = dir.path().join("sorted");
        fs::create_dir_all(&photos).unwrap();
        fs::create_dir_all(out.join("2024-10-08_181454_moose")).unwrap();
        fs::create_dir_all(out.join(UNSURE_DIR)).unwrap();
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 4).write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
        let (a, b) = (photos.join("a.jpg"), photos.join("b.jpg"));
        fs::write(&a, buf.get_ref()).unwrap();
        fs::write(&b, buf.get_ref()).unwrap();
        let original = fs::read(&a).unwrap();
        link(&a, &out.join("2024-10-08_181454_moose/a.jpg")).unwrap();
        link(&b, &out.join("unsure/b.jpg")).unwrap();
        let manifest = serde_json::json!({
            "2024-10-08_181454_moose/a.jpg": resolved(&a).to_string_lossy(),
            "unsure/b.jpg": resolved(&b).to_string_lossy(),
        });
        fs::write(out.join(MANIFEST), manifest.to_string()).unwrap();
        let results = format!(
            "{}\n{}\n",
            serde_json::json!({"path": a.to_string_lossy(), "labels": ["moose", "bobcat"]}),
            serde_json::json!({"path": b.to_string_lossy(), "labels": ["unidentified"]})
        );
        fs::write(out.join("results.jsonl"), results).unwrap();

        // into another folder, zipped
        let dest = dir.path().join("export");
        let zip_path = dir.path().join("export.zip");
        let r = export(&out, Some(&dest), Some(&zip_path)).unwrap();
        assert_eq!((r.tagged, r.plain.len()), (1, 0));
        let copy = dest.join("2024-10-08_181454_moose/a.jpg");
        assert!(!fs::symlink_metadata(&copy).unwrap().file_type().is_symlink());
        assert_eq!(xmp::read_keywords(&fs::read(&copy).unwrap()), Some(vec!["moose".to_string(), "bobcat".to_string()]));
        assert!(fs::symlink_metadata(dest.join("unsure/b.jpg")).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&a).unwrap(), original); // the original is untouched
        let mut z = zip::ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let names: Vec<String> = z.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.contains(&"export/2024-10-08_181454_moose/a.jpg".to_string()));
        assert!(names.contains(&"export/results.jsonl".to_string()));
        assert_eq!(z.by_name("export/2024-10-08_181454_moose/a.jpg").unwrap().compression(), zip::CompressionMethod::Stored);

        // in place, twice (the second run re-tags from the original)
        export(&out, None, None).unwrap();
        let r = export(&out, None, None).unwrap();
        assert_eq!(r.tagged, 1);
        let in_place = out.join("2024-10-08_181454_moose/a.jpg");
        assert!(!fs::symlink_metadata(&in_place).unwrap().file_type().is_symlink());
        assert_eq!(xmp::read_keywords(&fs::read(&in_place).unwrap()).unwrap().len(), 2);
        assert!(fs::symlink_metadata(out.join("unsure/b.jpg")).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&a).unwrap(), original);
    }
}
