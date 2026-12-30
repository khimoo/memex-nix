//! Reads the notebooks of older versions, which named them by the path and the page count.

use crate::{
    contents::hash,
    ink::{PdfTarget, Stroke},
};
use gtk::glib;
use rusqlite::Connection;
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize, Clone)]
struct OldTarget {
    page: usize,
    id: String,
    bounds: [f32; 4],
}
#[derive(Deserialize, Clone)]
struct OldStroke {
    #[serde(default)]
    pdf: Option<OldTarget>,
    points: Vec<(f64, f64, f64)>,
}
#[derive(Deserialize, Clone)]
struct OldId {
    page: usize,
    name: String,
    occurrence: usize,
}
#[derive(Deserialize, Clone)]
enum OldEntry {
    Hide(OldId),
    AddStroke(OldStroke),
    ClearAll(serde::de::IgnoredAny),
}

pub enum OldMark {
    Stroke(Stroke),
    Hide { name: String, occurrence: usize },
}
/// One step of the history. The names of the marks depend only on the step,
/// so that a second import finds the same marks.
pub enum Step {
    Add(String, usize, OldMark),
    /// The marks that a "clear all" took away.
    Clear(Vec<String>),
}
pub struct OldNotebook {
    pub steps: Vec<Step>,
    pub cursor: usize,
    /// Changes when the file does.
    pub state: String,
    _lock: File,
}

/// The sheet of an old notebook had every page side by side.
#[derive(Clone, Copy)]
struct Grid {
    pages: usize,
    cols: usize,
}
impl Grid {
    fn new(pages: usize) -> Self {
        let cols = ((pages as f64 * 2.).sqrt().ceil() as usize).clamp(1, pages.max(1));
        Self { pages, cols }
    }
    fn origin(self, page: usize) -> (f64, f64) {
        (
            24. + (page % self.cols) as f64 * 660.,
            24. + (page / self.cols) as f64 * 840.,
        )
    }
    /// The page that a point is on or next to.
    fn nearest(self, x: f64, y: f64) -> usize {
        let col = ((x / 660.).floor().max(0.) as usize).min(self.cols - 1);
        let row = ((y / 840.).floor().max(0.) as usize).min((self.pages - 1) / self.cols);
        (row * self.cols + col).min(self.pages - 1)
    }
}

/// The old notebooks of the PDF at `path`, for every page count that it had.
pub fn files(data: &Path, path: &Path) -> Vec<(PathBuf, usize)> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let key = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, bytes).unwrap();
    let mut found: Vec<_> = fs::read_dir(data)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name();
            let pages = name
                .to_str()?
                .strip_prefix(key.as_str())?
                .strip_prefix('-')?;
            let pages = pages.strip_suffix(".sqlite3")?.parse().ok()?;
            (pages > 0).then(|| (f.path(), pages))
        })
        .collect();
    found.sort();
    found
}

/// Reads a copy of the file, so that SQLite never writes to the original.
pub fn read(file: &Path, pages: usize) -> Result<OldNotebook> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(file.with_extension("lock"))?;
    lock.try_lock()
        .map_err(|_| "以前の版の Book Map がこの PDF を開いています")?;
    let copy = tempfile::tempdir()?;
    let mut state = vec![];
    for ending in ["sqlite3", "sqlite3-journal"] {
        match fs::read(file.with_extension(ending)) {
            Ok(bytes) => {
                fs::write(copy.path().join("old").with_extension(ending), &bytes)?;
                state.push(hash(&bytes));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && ending != "sqlite3" => {}
            Err(e) => return Err(e.into()),
        }
    }
    let db = Connection::open(copy.path().join("old.sqlite3"))?;
    let grid = Grid::new(pages);
    let (mut steps, mut ink) = (vec![], vec![]);
    let mut query = db.prepare("SELECT id,edit FROM history ORDER BY id")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let edit: String = row.get(1)?;
        if row.get::<_, usize>(0)? != steps.len() + 1 {
            return Err("以前の手書きの履歴が欠けています".into());
        }
        let id = format!("0-{:06}-{}", steps.len(), &hash(edit.as_bytes())[..16]);
        steps.push(match serde_json::from_str(&edit)? {
            OldEntry::Hide(OldId {
                page,
                name,
                occurrence,
            }) => Step::Add(id, page, OldMark::Hide { name, occurrence }),
            OldEntry::AddStroke(old) => {
                let &(x, y, _) = old.points.first().ok_or("以前の手書きに空の線があります")?;
                let page = old.pdf.as_ref().map_or(grid.nearest(x, y), |t| t.page);
                let (ox, oy) = grid.origin(page);
                let mut stroke = Stroke::new(old.pdf.map(|t| PdfTarget {
                    id: t.id,
                    bounds: t.bounds,
                }));
                for (x, y, p) in old.points {
                    stroke.push(x - ox, y - oy, p);
                }
                ink.push((id.clone(), stroke.pdf.is_some()));
                Step::Add(id, page, OldMark::Stroke(stroke))
            }
            OldEntry::ClearAll(_) => {
                let (kept, gone) = ink.into_iter().partition(|(_, pdf)| *pdf);
                ink = kept;
                let gone: Vec<(String, bool)> = gone;
                Step::Clear(gone.into_iter().map(|(id, _)| id).collect())
            }
        });
    }
    let cursor = db.query_row("SELECT cursor FROM state", [], |r| r.get(0))?;
    if cursor > steps.len() {
        return Err("以前の手書きの履歴の位置が不正です".into());
    }
    Ok(OldNotebook {
        steps,
        cursor,
        state: hash(state.join(" ").as_bytes()),
        _lock: lock,
    })
}
impl OldNotebook {
    /// The names of the marks that were visible.
    pub fn visible(&self) -> HashSet<&str> {
        let mut seen = HashSet::new();
        for step in &self.steps[..self.cursor] {
            match step {
                Step::Add(id, ..) => {
                    seen.insert(id.as_str());
                }
                Step::Clear(ids) => ids.iter().for_each(|id| {
                    seen.remove(id.as_str());
                }),
            }
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_ink_keeps_its_page() {
        // Positions in notebooks that the single-PDF viewer wrote.
        for (pages, page, origin) in [
            (1, 0, (24., 24.)),
            (3, 2, (1344., 24.)),
            (10, 7, (1344., 864.)),
            (400, 93, (24. + 6. * 660., 24. + 3. * 840.)),
        ] {
            let grid = Grid::new(pages);
            assert_eq!(grid.origin(page), origin, "{pages}");
            let (x, y) = origin;
            for (dx, dy) in [(0., 0.), (612., 792.), (-20., 400.), (300., 810.)] {
                assert_eq!(grid.nearest(x + dx, y + dy), page, "{pages}");
            }
        }
        // Ink outside every page still belongs to one.
        for (x, y) in [(-900., -900.), (9000., 9000.), (3000., 1000.)] {
            assert!((0..10).contains(&Grid::new(10).nearest(x, y)));
        }
    }
}
