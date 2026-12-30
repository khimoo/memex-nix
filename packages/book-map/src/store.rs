use crate::ink::{HistoryEntry, Ink};
use gtk::glib;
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
    cursor: usize,
    revision: u64,
}

impl Store {
    pub fn open(path: &Path, pages: i32) -> Result<(Self, Ink)> {
        let dir = glib::user_data_dir().join("book-map");
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&dir)?;
        let path = path.canonicalize()?;
        let key = glib::compute_checksum_for_data(
            glib::ChecksumType::Sha256,
            path.as_os_str().as_encoded_bytes(),
        )
        .unwrap();
        let stem = dir.join(format!("{key}-{pages}"));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(stem.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| "このPDFは別のウィンドウで開いているか、ロックできません。")?;
        let db = Connection::open(stem.with_extension("sqlite3"))?;
        db.execute_batch(
            "BEGIN;
 CREATE TABLE IF NOT EXISTS history(id INTEGER PRIMARY KEY, edit TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS state(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL);
 INSERT OR IGNORE INTO state VALUES (1,0);
 COMMIT;",
        )?;
        let cursor: usize = db.query_row("SELECT cursor FROM state", [], |r| r.get(0))?;
        let mut history = vec![];
        {
            let mut q = db.prepare("SELECT id,edit FROM history ORDER BY id")?;
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, usize>(0)? != history.len() + 1 {
                    return Err("履歴が欠けています".into());
                }
                history.push(serde_json::from_str::<HistoryEntry>(
                    &row.get::<_, String>(1)?,
                )?);
            }
        }
        if cursor > history.len() {
            return Err("履歴の位置が不正です".into());
        }
        let ink = Ink::restore(history, cursor);
        Ok((
            Self {
                db,
                _lock: lock,
                cursor,
                revision: ink.version(),
            },
            ink,
        ))
    }

    pub fn save(&mut self, ink: &mut Ink) -> Result<()> {
        if ink.active_stroke || self.revision == ink.version() {
            return Ok(());
        }
        let cursor = ink.undo_stack.len();
        let tx = self.db.transaction()?;
        if let Some(first) = ink.branch {
            tx.execute("DELETE FROM history WHERE id>?1", [first])?;
            for (index, edit) in ink
                .undo_stack
                .iter()
                .chain(ink.redo_stack.iter().rev())
                .enumerate()
                .skip(first)
            {
                tx.execute(
                    "INSERT INTO history VALUES(?1,?2)",
                    params![index + 1, serde_json::to_string(edit)?],
                )?;
            }
        }
        if cursor != self.cursor {
            tx.execute("UPDATE state SET cursor=?1", [cursor])?;
        }
        tx.commit()?;
        ink.branch = None;
        self.cursor = cursor;
        self.revision = ink.version();
        Ok(())
    }
}
