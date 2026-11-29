//! The sorted folder tree (moose-identifier SORTING_RULES.md section 3), identical on every OS.
//!
//! Photos are placed without copying wherever the OS allows: symlinks (Linux; Windows with
//! Developer Mode or admin), else hard links (Windows, same drive: no extra space), else copies.
//! `links.json` records what was placed where, so re-runs tidy up in every mode.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use sha1::{Digest, Sha1};

use crate::camtz::CameraTz;
use crate::rules::{ANIMALS, Event, PhotoLabels, UNIDENTIFIED};
use crate::store::resolved;

pub const MANIFEST: &str = "links.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Symlink,
    Hardlink,
    Copy,
}

impl How {
    fn plural(self) -> &'static str {
        match self {
            How::Symlink => "symlinks",
            How::Hardlink => "hardlinks",
            How::Copy => "copies",
        }
    }
}

pub struct Placer {
    out_dir: PathBuf,
    auto: bool,
    order: Vec<How>,
    pub used: BTreeMap<&'static str, usize>,
    previous: BTreeMap<String, String>,
    placed: BTreeMap<String, String>,
}

fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, link);
}

impl Placer {
    pub fn new(out_dir: &Path, mode: &str) -> Result<Placer> {
        let order = match mode {
            "auto" => vec![How::Symlink, How::Hardlink, How::Copy],
            "symlink" => vec![How::Symlink],
            "hardlink" => vec![How::Hardlink],
            "copy" => vec![How::Copy],
            other => bail!("link mode must be auto, symlink, hardlink or copy, not {other:?}"),
        };
        let manifest = out_dir.join(MANIFEST);
        let previous = if manifest.exists() { serde_json::from_str(&fs::read_to_string(manifest)?)? } else { BTreeMap::new() };
        Ok(Placer { out_dir: out_dir.to_path_buf(), auto: mode == "auto", order, used: BTreeMap::new(), previous, placed: BTreeMap::new() })
    }

    fn rel(&self, link: &Path) -> String {
        link.strip_prefix(&self.out_dir).unwrap_or(link).to_string_lossy().replace('\\', "/")
    }

    fn already(&self, link: &Path, target: &Path) -> bool {
        if let Ok(md) = fs::symlink_metadata(link) {
            if md.file_type().is_symlink() {
                return resolved(link) == target;
            }
            if self.previous.get(&self.rel(link)).map(String::as_str) == Some(&*target.to_string_lossy()) {
                return true;
            }
            return same_file::is_same_file(link, target).unwrap_or(false);
        }
        false
    }

    fn make(&mut self, link: &Path, target: &Path) -> Result<()> {
        let mut last_err: Option<std::io::Error> = None;
        for (i, how) in self.order.clone().into_iter().enumerate() {
            let r = match how {
                How::Symlink => symlink(target, link),
                How::Hardlink => fs::hard_link(target, link),
                How::Copy => fs::copy(target, link).map(|_| ()),
            };
            match r {
                Ok(()) => {
                    if i > 0 && self.auto {
                        let failed: Vec<&str> = self.order[..i].iter().map(|h| h.plural()).collect();
                        eprintln!(
                            "note: can't create {} here ({}); using {} instead",
                            failed.join("/"),
                            last_err.as_ref().map_or(String::new(), |e| e.to_string()),
                            how.plural()
                        );
                        self.order.drain(..i); // don't keep retrying what failed
                    }
                    *self.used.entry(how.plural()).or_default() += 1;
                    return Ok(());
                }
                Err(e) => last_err = Some(e),
            }
        }
        bail!("could not place {}: {}", target.display(), last_err.map_or(String::new(), |e| e.to_string()))
    }

    /// Put the photo in `folder`; a different photo with the same name gets `-<sha1[:8]>`.
    pub fn place(&mut self, folder: &Path, photo: &Path) -> Result<PathBuf> {
        let target = resolved(photo);
        fs::create_dir_all(folder)?;
        let name = target.file_name().unwrap_or_default();
        let mut link = folder.join(name);
        if !self.already(&link, &target) && fs::symlink_metadata(&link).is_ok() {
            let tag = &hex::encode(Sha1::digest(target.to_string_lossy().as_bytes()))[..8];
            let stem = target.file_stem().unwrap_or_default().to_string_lossy();
            let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            link = folder.join(format!("{stem}-{tag}{ext}"));
        }
        if !self.already(&link, &target) {
            self.make(&link, &target)?;
        }
        self.placed.insert(self.rel(&link), target.to_string_lossy().into_owned());
        Ok(link)
    }

    /// Remove what earlier runs placed for these photos but this run didn't, drop empty
    /// folders, and save links.json. Only photos sorted in this run are touched.
    pub fn finish(&mut self, photos: &HashSet<PathBuf>) -> Result<usize> {
        let photo_strs: HashSet<String> = photos.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut removed = 0;
        for (rel, src) in &self.previous {
            if !self.placed.contains_key(rel) && photo_strs.contains(src) {
                let p = self.out_dir.join(rel);
                if fs::symlink_metadata(&p).is_ok() {
                    fs::remove_file(&p)?;
                    removed += 1;
                }
            }
        }
        // symlinks from runs before links.json existed
        for entry in walkdir::WalkDir::new(&self.out_dir).min_depth(1).into_iter().filter_map(|e| e.ok()) {
            if entry.path_is_symlink() && !self.placed.contains_key(&self.rel(entry.path())) && photos.contains(&resolved(entry.path())) {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        let mut dirs: Vec<PathBuf> = walkdir::WalkDir::new(&self.out_dir)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_dir())
            .map(|e| e.into_path())
            .collect();
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in dirs {
            if fs::read_dir(&d)?.next().is_none() {
                fs::remove_dir(&d)?;
            }
        }
        let mut all: BTreeMap<String, String> = self
            .previous
            .iter()
            .filter(|(rel, src)| !photo_strs.contains(*src) && fs::symlink_metadata(self.out_dir.join(rel)).is_ok())
            .map(|(a, b)| (a.clone(), b.clone()))
            .collect();
        all.extend(self.placed.clone());
        let tmp = self.out_dir.join(format!("{MANIFEST}.part"));
        fs::write(&tmp, serde_json::to_string_pretty(&all)?)?;
        fs::rename(&tmp, self.out_dir.join(MANIFEST))?;
        Ok(removed)
    }
}

/// Same columns (and CRLF line endings) as the Python tool's csv writer.
pub fn write_events_csv(out_dir: &Path, events: &[Event], labels: &HashMap<PathBuf, PhotoLabels>, tz: &CameraTz) -> Result<()> {
    let columns: Vec<&str> = ANIMALS.iter().copied().chain([UNIDENTIFIED]).collect();
    let mut s = format!("folder,name,type,start,end,photos,{}\r\n", columns.join(","));
    for e in events {
        let counts: Vec<String> = columns
            .iter()
            .map(|a| e.photos.iter().filter(|p| labels[*p].keywords().iter().any(|k| k == a)).count().to_string())
            .collect();
        s.push_str(&format!(
            "{},{},{},{},{},{},{}\r\n",
            e.folder(),
            e.name(),
            e.kind(),
            tz.stamp(&e.start),
            tz.stamp(&e.end),
            e.photos.len(),
            counts.join(",")
        ));
    }
    fs::write(out_dir.join("events.csv"), s)?;
    Ok(())
}
