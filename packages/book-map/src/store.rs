//! The undo history of a notebook. It stays on this PC, and only one window can hold it.

use crate::notebook::Change;
use rusqlite::{Connection, params};
use std::{
    fs::{self, File},
    os::unix::fs::DirBuilderExt,
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Store {
    db: Connection,
    _lock: File,
    pub undo: Vec<Change>,
    pub redo: Vec<Change>,
    /// The first step that the file does not have yet.
    branch: Option<usize>,
    cursor: usize,
}

impl Store {
    pub fn open(dir: &Path, name: &str) -> Result<Self> {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(name).with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| "このPDFは別のウィンドウで開いています")?;
        let db = Connection::open(dir.join(name).with_extension("sqlite3"))?;
        // A power cut can take the last undo steps, but not the handwriting, which has its own files.
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        db.execute_batch(
            "BEGIN;
 CREATE TABLE IF NOT EXISTS history(id INTEGER PRIMARY KEY, edit TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS state(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL);
 INSERT OR IGNORE INTO state VALUES (1,0);
 COMMIT;",
        )?;
        let cursor: usize = db.query_row("SELECT cursor FROM state", [], |r| r.get(0))?;
        let mut undo = vec![];
        {
            let mut q = db.prepare("SELECT id,edit FROM history ORDER BY id")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, usize>(0)? != undo.len() + 1 {
                    return Err("履歴が欠けています".into());
                }
                undo.push(serde_json::from_str(&row.get::<_, String>(1)?)?);
            }
        }
        if cursor > undo.len() {
            return Err("履歴の位置が不正です".into());
        }
        let redo = undo.split_off(cursor).into_iter().rev().collect();
        Ok(Self {
            db,
            _lock: lock,
            undo,
            redo,
            branch: None,
            cursor,
        })
    }
    pub fn push(&mut self, change: Change) {
        let n = self.undo.len();
        self.branch = Some(self.branch.unwrap_or(n).min(n));
        self.redo.clear();
        self.undo.push(change);
    }
    /// Starts the history with steps from somewhere else.
    pub fn seed(&mut self, mut steps: Vec<Change>, cursor: usize) {
        self.redo = steps.split_off(cursor).into_iter().rev().collect();
        self.undo = steps;
        self.branch = Some(0);
    }
    pub fn save(&mut self) -> Result<()> {
        let cursor = self.undo.len();
        if self.branch.is_none() && cursor == self.cursor {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        if let Some(first) = self.branch {
            tx.execute("DELETE FROM history WHERE id>?1", [first])?;
            let steps = self.undo.iter().chain(self.redo.iter().rev());
            for (index, edit) in steps.enumerate().skip(first) {
                tx.execute(
                    "INSERT INTO history VALUES(?1,?2)",
                    params![index + 1, serde_json::to_string(edit)?],
                )?;
            }
        }
        tx.execute("UPDATE state SET cursor=?1", [cursor])?;
        tx.commit()?;
        self.branch = None;
        self.cursor = cursor;
        Ok(())
    }
}
