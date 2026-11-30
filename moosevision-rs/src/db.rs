//! `moosevision.db`: the review app's own SQLite database.
//!
//! It holds two things, neither of them labels (those stay in each output folder's `labels.jsonl`,
//! which `moosevision sort` and the Python tool share):
//!
//! - **workspaces**: a photos folder, the output folder it's sorted into, and whether it spans
//!   several camera sites. The app opens one at a time.
//! - **files**: each photo's SHA-256 and capture time, keyed by its path and valid while its size
//!   and modification time are unchanged, so a photo is read in full only once, ever.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::NaiveDateTime;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL,
    photos   TEXT NOT NULL,          -- photo folders, separated by ';' as in MOOSEVISION_INPUT
    out      TEXT NOT NULL,
    per_site INTEGER NOT NULL,
    labels   TEXT,                   -- label store, when not <out>/labels.jsonl
    created  TEXT NOT NULL,
    opened   TEXT,
    UNIQUE (photos, out)
);
CREATE TABLE IF NOT EXISTS files (
    path     TEXT PRIMARY KEY,
    size     INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    sha256   TEXT NOT NULL,
    taken    TEXT                    -- capture time, NULL when the photo has none
);
";

const TIME_FMT: &str = "%Y-%m-%dT%H:%M:%S";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub photos: String,
    pub out: PathBuf,
    pub per_site: bool,
    pub labels: Option<PathBuf>,
    pub created: String,
    pub opened: Option<String>,
}

impl Workspace {
    pub fn inputs(&self) -> Vec<PathBuf> {
        self.photos.split(';').filter(|s| !s.is_empty()).map(PathBuf::from).collect()
    }
}

/// What's known about a photo file: valid while its size and modification time match.
#[derive(Debug, Clone, PartialEq)]
pub struct FileFacts {
    pub size: u64,
    pub mtime_ns: i128,
    pub sha: String,
    pub taken: Option<NaiveDateTime>,
}

pub struct Db {
    conn: Connection,
}

/// `$MOOSEVISION_DB`, else `$XDG_DATA_HOME/moosevision/moosevision.db` (`~/.local/share/...`).
pub fn default_path() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    data.join("moosevision").join("moosevision.db")
}

fn now() -> String {
    chrono::Local::now().format(TIME_FMT).to_string()
}

fn row_workspace(r: &rusqlite::Row) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        id: r.get(0)?,
        name: r.get(1)?,
        photos: r.get(2)?,
        out: PathBuf::from(r.get::<_, String>(3)?),
        per_site: r.get(4)?,
        labels: r.get::<_, Option<String>>(5)?.map(PathBuf::from),
        created: r.get(6)?,
        opened: r.get(7)?,
    })
}

const WS_COLS: &str = "id, name, photos, out, per_site, labels, created, opened";

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        Db::init(conn).with_context(|| format!("setting up {}", path.display()))
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Db> {
        Db::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db { conn })
    }

    // ------------------------------------------------------------ workspaces

    /// Most recently opened first.
    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        let mut q = self.conn.prepare(&format!("SELECT {WS_COLS} FROM workspaces ORDER BY opened IS NULL, opened DESC, id DESC"))?;
        let rows = q.query_map([], row_workspace)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn workspace(&self, id: i64) -> Result<Option<Workspace>> {
        Ok(self.conn.query_row(&format!("SELECT {WS_COLS} FROM workspaces WHERE id = ?1"), [id], row_workspace).optional()?)
    }

    pub fn find_workspace(&self, photos: &str, out: &Path) -> Result<Option<Workspace>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {WS_COLS} FROM workspaces WHERE photos = ?1 AND out = ?2"), params![photos, out.to_string_lossy()], row_workspace)
            .optional()?)
    }

    pub fn add_workspace(&self, name: &str, photos: &str, out: &Path, per_site: bool, labels: Option<&Path>) -> Result<Workspace> {
        if self.find_workspace(photos, out)?.is_some() {
            bail!("there is already a workspace for these photos and this output folder");
        }
        self.conn.execute(
            "INSERT INTO workspaces (name, photos, out, per_site, labels, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![name, photos, out.to_string_lossy(), per_site, labels.map(|l| l.to_string_lossy().into_owned()), now()],
        )?;
        Ok(self.workspace(self.conn.last_insert_rowid())?.expect("just added"))
    }

    pub fn rename_workspace(&self, id: i64, name: &str) -> Result<bool> {
        Ok(self.conn.execute("UPDATE workspaces SET name = ?2 WHERE id = ?1", params![id, name])? > 0)
    }

    /// How the photos are laid out: one output tree per site, and where the label store is.
    pub fn set_layout(&self, id: i64, per_site: bool, labels: Option<&Path>) -> Result<()> {
        self.conn.execute(
            "UPDATE workspaces SET per_site = ?2, labels = ?3 WHERE id = ?1",
            params![id, per_site, labels.map(|l| l.to_string_lossy().into_owned())],
        )?;
        Ok(())
    }

    /// Point a workspace at another output folder (its labels live there: labels.jsonl).
    pub fn set_out(&self, id: i64, out: &Path) -> Result<bool> {
        let w = self.workspace(id)?;
        if let Some(w) = &w
            && let Some(other) = self.find_workspace(&w.photos, out)?
            && other.id != id
        {
            bail!("workspace {:?} already has these photos and this output folder", other.name);
        }
        Ok(self.conn.execute("UPDATE workspaces SET out = ?2 WHERE id = ?1", params![id, out.to_string_lossy()])? > 0)
    }

    pub fn touch_workspace(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE workspaces SET opened = ?2 WHERE id = ?1", params![id, now()])?;
        Ok(())
    }

    /// Forget a workspace. Its photos and output folder are left as they are.
    pub fn remove_workspace(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM workspaces WHERE id = ?1", [id])? > 0)
    }

    // ------------------------------------------------------------ the file cache

    /// Everything known about the files under these folders, by path.
    pub fn files_under(&self, folders: &[PathBuf]) -> Result<HashMap<String, FileFacts>> {
        let mut out = HashMap::new();
        let mut q = self.conn.prepare("SELECT path, size, mtime_ns, sha256, taken FROM files WHERE path >= ?1 AND path < ?2")?;
        for folder in folders {
            // every path that starts with "<folder>/": a range scan on the primary key
            let mut lo = crate::store::resolved(folder).to_string_lossy().into_owned();
            if !lo.ends_with(std::path::MAIN_SEPARATOR) {
                lo.push(std::path::MAIN_SEPARATOR);
            }
            let mut hi = lo.clone();
            hi.pop();
            hi.push(char::from(std::path::MAIN_SEPARATOR as u8 + 1));
            let rows = q.query_map(params![lo, hi], |r| {
                let taken: Option<String> = r.get(4)?;
                Ok((
                    r.get::<_, String>(0)?,
                    FileFacts {
                        size: r.get::<_, i64>(1)? as u64,
                        mtime_ns: r.get::<_, i64>(2)? as i128,
                        sha: r.get(3)?,
                        taken: taken.and_then(|t| NaiveDateTime::parse_from_str(&t, TIME_FMT).ok()),
                    },
                ))
            })?;
            for row in rows {
                let (path, facts) = row?;
                out.insert(path, facts);
            }
        }
        Ok(out)
    }

    /// Remember files just read, in one transaction.
    pub fn save_files<'a>(&mut self, files: impl IntoIterator<Item = (&'a str, &'a FileFacts)>) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        {
            let mut q = tx.prepare("INSERT OR REPLACE INTO files (path, size, mtime_ns, sha256, taken) VALUES (?1, ?2, ?3, ?4, ?5)")?;
            for (path, f) in files {
                q.execute(params![path, f.size as i64, f.mtime_ns as i64, f.sha, f.taken.map(|t| t.format(TIME_FMT).to_string())])?;
                n += 1;
            }
        }
        tx.commit()?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaces_and_files() {
        let db = Db::in_memory().unwrap();
        let a = db.add_workspace("cams", "/p/Moose Cameras", Path::new("/p/sorted"), true, None).unwrap();
        assert!(db.add_workspace("again", "/p/Moose Cameras", Path::new("/p/sorted"), true, None).is_err());
        let b = db.add_workspace("other", "/q;/r", Path::new("/q-sorted"), false, None).unwrap();
        assert_eq!(b.inputs(), vec![PathBuf::from("/q"), PathBuf::from("/r")]);
        db.touch_workspace(a.id).unwrap();
        assert_eq!(db.workspaces().unwrap().iter().map(|w| w.id).collect::<Vec<_>>(), vec![a.id, b.id]);
        assert!(db.rename_workspace(b.id, "renamed").unwrap());
        assert_eq!(db.workspace(b.id).unwrap().unwrap().name, "renamed");
        assert!(db.remove_workspace(b.id).unwrap());
        assert_eq!(db.workspaces().unwrap().len(), 1);

        let mut db = db;
        let t = NaiveDateTime::parse_from_str("2024-10-08T18:14:50", TIME_FMT).unwrap();
        let f1 = FileFacts { size: 10, mtime_ns: 1_794_882_131_831_114_979, sha: "aa".into(), taken: Some(t) };
        let f2 = FileFacts { size: 11, mtime_ns: 6, sha: "bb".into(), taken: None };
        let f3 = FileFacts { size: 12, mtime_ns: 7, sha: "cc".into(), taken: None };
        db.save_files([("/x/cams/Site 1/a.jpg", &f1), ("/x/cams/b.jpg", &f2), ("/x/cams-old/c.jpg", &f3)]).unwrap();
        let got = db.files_under(&[PathBuf::from("/x/cams")]).unwrap();
        assert_eq!(got.len(), 2); // not the sibling folder that shares the prefix
        assert_eq!(got["/x/cams/Site 1/a.jpg"], f1);
        assert_eq!(got["/x/cams/b.jpg"], f2);
    }
}
