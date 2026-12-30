//! The handwriting on a PDF. It is shared through the Vault and follows the PDF, not its path.
//!
//! `Desks/.bookmap/` holds:
//! - `layouts/<layout>.json`: the pages of one state of a PDF. It never changes.
//! - `<notebook>/ink-<writer>-<number>.json`: what one PC changed in the handwriting of a PDF.
//!   A full file is never written again, so Git does not store the same ink many times.
//! - `<notebook>/about-<writer>.json`: where one writer saw the PDF, and with which pages.
//!
//! Every writer has its own files, so Git never has to merge one. The Obsidian plugin
//! Book Map Links is a writer, too: it notes where a PDF moved.

use crate::{
    annotations::Id,
    contents::{self, Contents, PageRef},
    ink::{PdfTarget, Stroke},
    legacy::{self, OldMark, Step},
    place::Place,
    store::Store,
};
use gtk::glib;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

type Result<T> = std::result::Result<T, String>;

/// The folder of the notebooks in `Desks/`. The sync tools and Obsidian skip its hidden name.
const FOLDER: &str = "Desks/.bookmap";
/// How many marks one file holds.
const FULL: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum What {
    Stroke(Stroke),
    /// Hides an annotation of the PDF.
    Hide {
        name: String,
        occurrence: usize,
    },
}
/// Something that the user put on a page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    #[serde(flatten)]
    page: PageRef,
    #[serde(flatten)]
    what: What,
}
type Marks = Vec<(String, Mark)>;

/// One step of the undo history.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Change {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gone: Marks,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    new: Marks,
}

/// What several writers know about one thing, brought together in any order.
trait Absorb {
    fn absorb(&mut self, other: Self);
}

/// The last state of a mark. A mark that was erased or undone is None.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// How often the mark changed. The highest count wins.
    n: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<Mark>,
}
type Entries = BTreeMap<String, Entry>;
impl Absorb for Entries {
    fn absorb(&mut self, other: Self) {
        for (id, entry) in other {
            match self.get(&id) {
                // After the same number of changes, a visible mark wins, so that no ink is lost.
                Some(old) if (old.n, old.mark.is_some()) >= (entry.n, entry.mark.is_some()) => {}
                _ => {
                    self.insert(id, entry);
                }
            }
        }
    }
}

/// How a PDF is recognized.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct About {
    /// Paths in the Vault. The one with the highest number is the latest.
    paths: BTreeMap<String, u64>,
    #[serde(default)]
    layouts: BTreeSet<String>,
    /// The document ID of quaderno-sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    document: Option<String>,
}
impl Absorb for About {
    fn absorb(&mut self, other: Self) {
        for (path, n) in other.paths {
            let old = self.paths.entry(path).or_default();
            *old = n.max(*old);
        }
        self.layouts.extend(other.layouts);
        self.document = self.document.take().max(other.document);
    }
}
impl About {
    fn latest(&self) -> Option<(&str, u64)> {
        let latest = self.paths.iter().max_by_key(|(path, n)| (**n, *path));
        latest.map(|(path, n)| (path.as_str(), *n))
    }
    fn is_at(&self, path: &str) -> bool {
        self.latest().is_some_and(|(p, _)| p == path)
    }
    /// Copies of one PDF get different document IDs on the QUADERNO.
    fn may_be(&self, pdf: &Contents) -> bool {
        match (&self.document, &pdf.document) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }
    fn is(&self, pdf: &Contents) -> bool {
        let same = self.document.is_some() && self.document == pdf.document;
        self.may_be(pdf) && (same || self.layouts.contains(&pdf.layout))
    }
}

fn read<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}
fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
fn write_file(path: &Path, value: &impl Serialize) -> Result<Vec<u8>> {
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// The file of this PC, with the content that the file must get.
struct Own<T> {
    file: PathBuf,
    value: T,
    disk: Option<Vec<u8>>,
    changed: bool,
}
impl<T: Absorb + Default + Clone + Serialize + DeserializeOwned> Own<T> {
    fn open(file: PathBuf) -> Result<Self> {
        let disk = read_file(&file)?;
        let value = disk.as_deref().map_or(Ok(T::default()), read);
        let value = value.map_err(|e| format!("{} を読めません。{e}", file.display()))?;
        Ok(Self {
            file,
            value,
            disk,
            changed: false,
        })
    }
    /// Returns true if the file had something new.
    fn save(&mut self) -> Result<bool> {
        if !self.changed {
            return Ok(false);
        }
        // Git or a backup can bring back another state of the file.
        let disk = read_file(&self.file)?;
        let other = if disk == self.disk { None } else { disk };
        if let Some(bytes) = &other {
            self.value.absorb(read(bytes)?);
        }
        self.disk = Some(write_file(&self.file, &self.value)?);
        self.changed = false;
        Ok(other.is_some())
    }
}

impl Own<Entries> {
    /// The first file of this PC in a notebook that can take more marks.
    fn vacant(folder: &Path, writer: &str) -> Self {
        let mut files = (0..).map(|n| folder.join(format!("ink-{writer}-{n}.json")));
        let vacant = |file| Self::open(file).ok().filter(|own| own.value.len() < FULL);
        files.find_map(vacant).unwrap()
    }
}

/// Where the notebooks are.
#[derive(Clone)]
pub struct Shelf {
    place: Place,
    folder: PathBuf,
    /// The files that stay on this PC.
    data: PathBuf,
    writer: String,
}
/// A notebook as every writer together describes it.
struct Known {
    id: String,
    about: About,
    own: About,
}
/// Handwriting that may belong to a PDF, which only the user can tell.
pub struct Offer {
    pub path: String,
    marks: Marks,
}

impl Shelf {
    pub fn new(place: &Place, data: &Path) -> Self {
        // Not a stored name, since a copied home folder would bring it to another PC.
        let machine = fs::read_to_string("/etc/machine-id");
        let machine = machine.unwrap_or_else(|_| glib::host_name().into());
        let writer = format!("{}\n{}", machine.trim(), data.display());
        Self {
            place: place.clone(),
            folder: place.root.join(FOLDER),
            data: data.into(),
            writer: contents::hash(writer.as_bytes())[..16].into(),
        }
    }
    /// The path of a PDF as every PC knows it.
    fn shared(&self, path: &Path) -> String {
        let library =
            || Some(Path::new("Library").join(path.strip_prefix(&self.place.library).ok()?));
        let shared = path.strip_prefix(&self.place.root).map(Path::to_owned);
        let shared = shared.ok().or_else(library).unwrap_or_else(|| path.into());
        shared.to_string_lossy().into_owned()
    }
    fn file(&self, shared: &str) -> PathBuf {
        match Path::new(shared).strip_prefix("Library") {
            Ok(rest) => self.place.library.join(rest),
            Err(_) => self.place.root.join(shared),
        }
    }
    fn layout_file(&self, layout: &str) -> PathBuf {
        self.folder
            .join("layouts")
            .join(layout)
            .with_extension("json")
    }
    fn layout(&self, layout: &str) -> Option<contents::Pages> {
        read(&fs::read(self.layout_file(layout)).ok()?).ok()
    }
    /// Saves the pages of a PDF, so that a reference to one of them can be followed later.
    pub fn keep(&self, pdf: &Contents) -> Result<()> {
        // A damaged file is replaced, since its content follows from its name.
        match self.layout(&pdf.layout) {
            Some(pages) if pages == pdf.pages => Ok(()),
            _ => write_file(&self.layout_file(&pdf.layout), &pdf.pages).map(|_| ()),
        }
    }
    pub fn find(&self, page: &PageRef, pdf: &Contents) -> Option<usize> {
        match page.at == pdf.layout {
            true => pdf.find(page, &pdf.pages),
            false => pdf.find(page, &self.layout(&page.at)?),
        }
    }

    /// The files of one kind in a notebook, by their writer. Adds the unreadable ones to `broken`.
    fn files<T: DeserializeOwned>(
        &self,
        id: &str,
        kind: &str,
        broken: &mut Vec<String>,
    ) -> Vec<(String, T)> {
        let mut found = vec![];
        for file in fs::read_dir(self.folder.join(id))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = file.file_name().to_string_lossy().into_owned();
            let writer = name
                .strip_prefix(kind)
                .and_then(|n| n.strip_suffix(".json"));
            let Some(writer) = writer else { continue };
            match fs::read(file.path())
                .map_err(|e| e.to_string())
                .and_then(|b| read(&b))
            {
                Ok(value) => found.push((writer.to_string(), value)),
                Err(_) => broken.push(format!("{FOLDER}/{id}/{name}")),
            }
        }
        found
    }
    fn notebooks(&self, broken: &mut Vec<String>) -> Vec<Known> {
        let mut all = vec![];
        for folder in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let id = folder.file_name().to_string_lossy().into_owned();
            let (mut about, mut own) = (About::default(), About::default());
            let files = self.files::<About>(&id, "about-", broken);
            if files.is_empty() {
                continue;
            }
            for (writer, part) in files {
                if writer == self.writer {
                    own = part.clone();
                }
                about.absorb(part);
            }
            all.push(Known { id, about, own });
        }
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }
    fn marks(&self, id: &str, broken: &mut Vec<String>) -> Entries {
        let mut entries = Entries::new();
        for (_, part) in self.files(id, "ink-", broken) {
            entries.absorb(part);
        }
        entries
    }

    /// Finds the notebook of the PDF at `path`, and other ones that may belong to it.
    fn identify(
        &self,
        here: &str,
        pdf: &Contents,
        broken: &mut Vec<String>,
    ) -> (String, Vec<Known>) {
        let mut all = self.notebooks(broken);
        let latest = |k: &&Known| k.about.latest().map(|(_, n)| n);
        // A PDF that is still where it was seen is not the one that moved here.
        let away = |k: &Known| {
            k.about.latest().is_none_or(|(path, _)| {
                let file = self.file(path);
                let moved = || Contents::read(&file).is_ok_and(|other| !k.about.is(&other));
                path != here && (!file.is_file() || k.about.is(pdf) && moved())
            })
        };
        // It moved if this PC saw it there before, or if the paths say so. If neither is true,
        // it can also be a copy of a PDF that did not arrive on this PC yet.
        let moved = |k: &Known| {
            let seen = k
                .about
                .latest()
                .is_some_and(|(p, _)| k.own.paths.contains_key(p));
            (seen || k.about.paths.contains_key(here)) && k.about.is(pdf) && away(k)
        };
        let at_home = all
            .iter()
            .filter(|k| k.about.is_at(here) && k.about.is(pdf));
        // The path stays the same if only the pages changed.
        let changed = || {
            all.iter()
                .filter(|k| k.about.is_at(here) && k.about.may_be(pdf))
        };
        let found = at_home.max_by_key(latest).or_else(|| {
            let moved: Vec<_> = all.iter().filter(|k| moved(k)).collect();
            match moved[..] {
                [] => changed().max_by_key(latest),
                [only] => Some(only),
                _ => None,
            }
        });
        let found = found.map(|k| k.id.clone());
        let id = found.unwrap_or_else(|| {
            // PCs that start a notebook for the same PDF use the same name.
            let names =
                (0..).map(|n| contents::hash(format!("{n}\n{here}").as_bytes())[..16].to_string());
            let mut free = names.filter(|name| all.iter().all(|k| k.id != *name));
            free.next().unwrap()
        });
        all.retain(|k| {
            let shares = || {
                let mut layouts = k.about.layouts.iter().filter_map(|l| self.layout(l));
                layouts.any(|pages| pdf.shares_a_page(&pages))
            };
            let near = k.about.is(pdf) || k.about.may_be(pdf) && shares();
            k.id != id && (k.about.is_at(here) || near && away(k))
        });
        (id, all)
    }
}

/// The handwriting on one PDF, with its history.
pub struct Notebook {
    shelf: Shelf,
    pub id: String,
    here: String,
    pdf: Contents,
    /// The marks of every writer together.
    entries: Entries,
    ink: Own<Entries>,
    about: Own<About>,
    /// What every writer together says about the PDF.
    known: About,
    pub store: Store,
    /// Old notebooks that are in `ink` now, with the state that was read.
    imported: Vec<(PathBuf, Imported)>,
    /// Where each visible mark is, or None if its page is not certain.
    pages: BTreeMap<String, Option<usize>>,
    pub hidden: HashSet<Id>,
    pub offers: Vec<Offer>,
    broken: Vec<String>,
    stamps: Stamps,
}
type Stamps = BTreeMap<PathBuf, (SystemTime, u64)>;
#[derive(PartialEq, Serialize, Deserialize)]
struct Imported {
    notebook: String,
    state: String,
}

impl Notebook {
    /// Returns the name of the notebook that belongs to the PDF now.
    pub fn name(shelf: &Shelf, path: &Path, pdf: &Contents) -> String {
        shelf.identify(&shelf.shared(path), pdf, &mut vec![]).0
    }
    pub fn open(shelf: &Shelf, path: &Path, pdf: Contents) -> Result<Self> {
        let here = shelf.shared(path);
        let (id, _) = shelf.identify(&here, &pdf, &mut vec![]);
        let store = Store::open(&shelf.data.join("ink"), &id).map_err(|e| e.to_string())?;
        let folder = shelf.folder.join(&id);
        let about = folder.join(format!("about-{}.json", shelf.writer));
        let mut notebook = Self {
            shelf: shelf.clone(),
            ink: Own::vacant(&folder, &shelf.writer),
            about: Own::open(about)?,
            id,
            here,
            pdf,
            entries: Entries::new(),
            known: About::default(),
            store,
            imported: vec![],
            pages: BTreeMap::new(),
            hidden: HashSet::new(),
            offers: vec![],
            broken: vec![],
            stamps: Stamps::new(),
        };
        notebook.read();
        notebook.import(path);
        notebook.recognize();
        notebook.locate();
        // The next PDF must see what this one claims. A failure is tried again with the next ink.
        let _ = notebook.save();
        Ok(notebook)
    }
    /// Goes on with the same notebook after the PDF changed.
    pub fn update(&mut self, pdf: Contents) {
        self.pdf = pdf;
        self.read();
        self.recognize();
        self.locate();
    }

    /// Reads what the other writers have.
    fn read(&mut self) {
        self.stamps = self.stamps_now();
        self.broken.clear();
        let (_, others) = self.shelf.identify(&self.here, &self.pdf, &mut self.broken);
        self.entries = self.shelf.marks(&self.id, &mut self.broken);
        self.entries.absorb(self.ink.value.clone());
        self.known = self.about.value.clone();
        for (_, about) in self.shelf.files(&self.id, "about-", &mut self.broken) {
            self.known.absorb(about);
        }
        self.offers.clear();
        for other in others {
            let marks = self.shelf.marks(&other.id, &mut self.broken).into_iter();
            let new = marks.filter(|(id, _)| !self.entries.contains_key(id));
            let marks: Marks = new.filter_map(|(id, e)| Some((id, e.mark?))).collect();
            if !marks.is_empty() {
                let path = other.about.latest().map_or("", |(path, _)| path).into();
                self.offers.push(Offer { path, marks });
            }
        }
        self.broken.sort();
        self.broken.dedup();
    }
    fn stamps_now(&self) -> Stamps {
        let mut stamps = Stamps::new();
        let own = [&self.ink.file, &self.about.file];
        let folders = fs::read_dir(&self.shelf.folder).into_iter().flatten();
        for folder in folders.flatten() {
            let mine = folder.file_name() == *self.id;
            for file in fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                let about = file.file_name().as_encoded_bytes().starts_with(b"about-");
                let wanted = (mine || about) && !own.contains(&&file.path());
                let Some(meta) = wanted.then(|| file.metadata().ok()).flatten() else {
                    continue;
                };
                if let Ok(time) = meta.modified() {
                    stamps.insert(file.path(), (time, meta.len()));
                }
            }
        }
        stamps
    }
    /// Takes in what another PC wrote. Returns true if there was something.
    pub fn refresh(&mut self) -> bool {
        if self.stamps == self.stamps_now() {
            return false;
        }
        self.read();
        self.locate();
        true
    }
    /// Whether a page number means the same page in every state of the PDF that is known.
    pub fn is_certain(&self, page: usize) -> bool {
        self.known.layouts.iter().all(|at| {
            let near = vec![];
            let then = PageRef {
                at: at.clone(),
                page,
                near,
            };
            self.shelf.find(&then, &self.pdf) == Some(page)
        })
    }
    /// Without handwriting, another PC can still decide which notebook the PDF has.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.store.undo.is_empty() && self.store.redo.is_empty()
    }

    /// Notes the path and the pages of the PDF, if there is handwriting to find again.
    fn recognize(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let known = &self.known;
        let own = &mut self.about.value;
        let before = own.clone();
        let n = known.latest().map_or(0, |(_, n)| n);
        if !known.is_at(&self.here) {
            own.paths.insert(self.here.clone(), n + 1);
        } else if !own.paths.contains_key(&self.here) {
            own.paths.insert(self.here.clone(), n);
        }
        let used = self.entries.values().filter_map(|e| e.mark.as_ref());
        let used = used.into_iter().any(|m| m.page.at == self.pdf.layout);
        let mut layouts = known.layouts.iter().filter_map(|l| self.shelf.layout(l));
        // Another PDF can take the place of this one. Its pages must not lead here.
        let same = used || layouts.any(|pages| self.pdf.shares_a_page(&pages));
        if same && !known.layouts.contains(&self.pdf.layout) {
            own.layouts.insert(self.pdf.layout.clone());
        }
        if same && known.document.is_none() {
            own.document = self.pdf.document.clone();
        }
        self.about.changed |= *own != before;
        self.known.absorb(own.clone());
    }

    /// Takes the handwriting of older versions over. Their files stay as they are.
    fn import(&mut self, path: &Path) {
        let mut files = legacy::files(&self.shelf.data, path);
        files.sort_by_key(|(_, pages)| *pages != self.pdf.pages.len());
        for (file, pages) in files {
            if let Err(e) = self.import_file(&file, pages) {
                eprintln!("{}: {e}", file.display());
                self.broken.push(file.display().to_string());
            }
        }
    }
    fn import_file(
        &mut self,
        file: &Path,
        pages: usize,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let receipt = file.with_extension("imported");
        let before = match read_file(&receipt)? {
            Some(bytes) => Some(read::<Imported>(&bytes)?),
            None => None,
        };
        if before.as_ref().is_some_and(|b| b.notebook != self.id) {
            return Ok(());
        }
        let old = legacy::read(file, pages)?;
        let now = Imported {
            notebook: self.id.clone(),
            state: old.state.clone(),
        };
        if before.as_ref() == Some(&now) {
            return Ok(());
        }
        // The old notebook knows only page numbers. They are certain if the PDF had this
        // number of pages in one way only.
        let mut layouts = BTreeSet::from([self.pdf.layout.clone()]);
        layouts.extend(self.known.layouts.iter().cloned());
        let count = |l: &String| match *l == self.pdf.layout {
            true => Some(self.pdf.pages.len()),
            false => self.shelf.layout(l).map(|l| l.len()),
        };
        let fitting: Vec<_> = layouts.iter().filter(|l| count(l) == Some(pages)).collect();
        let at = match fitting[..] {
            [layout] => layout.clone(),
            _ => format!("unknown-{pages}"),
        };
        let mut marks = HashMap::new();
        let mut steps = vec![];
        let visible = old.visible();
        for step in &old.steps {
            steps.push(match step {
                Step::Add(id, page, what) => {
                    let page = match at == self.pdf.layout && *page < pages {
                        true => self.pdf.refer(*page),
                        false => PageRef {
                            at: at.clone(),
                            page: *page,
                            near: vec![],
                        },
                    };
                    let what = match what {
                        OldMark::Stroke(stroke) => What::Stroke(stroke.clone()),
                        OldMark::Hide { name, occurrence } => What::Hide {
                            name: name.clone(),
                            occurrence: *occurrence,
                        },
                    };
                    let mark = Mark { page, what };
                    marks.insert(id.clone(), mark.clone());
                    Change {
                        gone: vec![],
                        new: vec![(id.clone(), mark)],
                    }
                }
                Step::Clear(ids) => Change {
                    gone: ids
                        .iter()
                        .map(|id| (id.clone(), marks[id].clone()))
                        .collect(),
                    new: vec![],
                },
            });
        }
        for (id, mark) in marks.iter().filter(|(id, _)| visible.contains(id.as_str())) {
            if !self.entries.contains_key(id) {
                self.set(id, Some(mark));
            }
        }
        if pages == self.pdf.pages.len() && self.store.undo.is_empty() && self.store.redo.is_empty()
        {
            self.store.seed(steps, old.cursor);
        }
        self.imported.push((receipt, now));
        Ok(())
    }

    pub fn save(&mut self) -> Result<()> {
        if self.ink.changed || self.about.changed {
            self.shelf.keep(&self.pdf)?;
        }
        if self.ink.changed && Own::<Entries>::open(self.ink.file.clone()).is_err() {
            // The file was damaged after it was opened, so the marks in it go to another one.
            let folder = self.shelf.folder.join(&self.id);
            let mut ink = Own::vacant(&folder, &self.shelf.writer);
            ink.value.absorb(std::mem::take(&mut self.ink.value));
            ink.changed = true;
            self.ink = ink;
        }
        if self.ink.save()? {
            self.read();
            self.locate();
        }
        if self.ink.value.len() >= FULL {
            let folder = self.shelf.folder.join(&self.id);
            self.ink = Own::vacant(&folder, &self.shelf.writer);
        }
        self.about.save()?;
        self.store.save().map_err(|e| e.to_string())?;
        while let Some((receipt, state)) = self.imported.last() {
            write_file(receipt, state)?;
            self.imported.pop();
        }
        Ok(())
    }

    /// Finds the pages of the visible marks.
    fn locate(&mut self) {
        let mut known = HashMap::new();
        let mut layouts = HashMap::from([(self.pdf.layout.clone(), Some(self.pdf.pages.clone()))]);
        let visible = self
            .entries
            .iter()
            .filter_map(|(id, e)| Some((id, e.mark.as_ref()?)));
        let find = |(id, mark): (&String, &Mark)| {
            let page = known.entry(mark.page.clone());
            let page = page.or_insert_with(|| {
                let at = &mark.page.at;
                let then = layouts.entry(at.clone());
                let then = then.or_insert_with(|| self.shelf.layout(at)).as_ref()?;
                self.pdf.find(&mark.page, then)
            });
            (id.clone(), *page)
        };
        self.pages = visible.map(find).collect();
        self.hidden.clear();
        for (id, page) in &self.pages {
            let mark = self.entries[id].mark.as_ref();
            if let (Some(page), Some(What::Hide { name, occurrence })) =
                (page, mark.map(|m| &m.what))
            {
                self.hidden.insert(Id {
                    page: *page as i32,
                    name: name.clone(),
                    occurrence: *occurrence,
                });
            }
        }
    }
    fn set(&mut self, id: &str, mark: Option<&Mark>) {
        let old = self.entries.get(id);
        if old.is_some_and(|old| old.mark.is_some() == mark.is_some()) {
            return;
        }
        let entry = Entry {
            n: old.map_or(0, |old| old.n) + 1,
            mark: mark.cloned(),
        };
        self.entries.insert(id.into(), entry.clone());
        self.ink.value.insert(id.into(), entry);
        self.ink.changed = true;
    }
    fn apply(&mut self, gone: &Marks, new: &Marks) {
        for (id, _) in gone {
            self.set(id, None);
        }
        for (id, mark) in new {
            self.set(id, Some(mark));
        }
        self.recognize();
        self.locate();
    }
    fn record(&mut self, change: Change) {
        self.apply(&change.gone, &change.new);
        self.store.push(change);
    }
    pub fn undo(&mut self) {
        if let Some(change) = self.store.undo.pop() {
            self.apply(&change.new, &change.gone);
            self.store.redo.push(change);
        }
    }
    pub fn redo(&mut self) {
        if let Some(change) = self.store.redo.pop() {
            self.apply(&change.gone, &change.new);
            self.store.undo.push(change);
        }
    }

    fn mark(&self, page: i32, what: What) -> (String, Mark) {
        let page = self.pdf.refer(page as usize);
        (new_id(), Mark { page, what })
    }
    pub fn add(&mut self, page: i32, stroke: Stroke) {
        let new = vec![self.mark(page, What::Stroke(stroke))];
        self.record(Change { gone: vec![], new });
    }
    pub fn hide(&mut self, id: Id) {
        let what = What::Hide {
            name: id.name,
            occurrence: id.occurrence,
        };
        let new = vec![self.mark(id.page, what)];
        self.record(Change { gone: vec![], new });
    }
    /// The visible marks whose page and content pass the filter.
    fn select(&self, filter: impl Fn(Option<usize>, &Mark) -> bool) -> Marks {
        let marks = self.pages.iter().filter_map(|(id, page)| {
            let mark = self.entries[id].mark.as_ref()?;
            filter(*page, mark).then(|| (id.clone(), mark.clone()))
        });
        marks.collect()
    }
    pub fn strokes(&self) -> impl Iterator<Item = (i32, &Stroke)> {
        self.pages.iter().filter_map(|(id, page)| {
            let What::Stroke(stroke) = &self.entries[id].mark.as_ref()?.what else {
                return None;
            };
            Some(((*page)? as i32, stroke))
        })
    }
    pub fn has_notes(&self) -> bool {
        self.strokes().any(|(_, s)| s.pdf.is_none())
    }
    /// Erases the lines that are not from the PDF pen.
    pub fn clear(&mut self) {
        let note = |m: &Mark| matches!(&m.what, What::Stroke(s) if s.pdf.is_none());
        let gone = self.select(|page, mark| page.is_some() && note(mark));
        self.record(Change { gone, new: vec![] });
    }

    /// The pages that are missing or not certain, with the number of lines on each.
    pub fn lost(&self) -> BTreeMap<PageRef, usize> {
        let mut lost = BTreeMap::new();
        for (_, mark) in self.select(|page, m| page.is_none() && matches!(m.what, What::Stroke(_)))
        {
            *lost.entry(mark.page).or_default() += 1;
        }
        lost
    }
    /// Puts the marks of a lost page on another page.
    pub fn rescue(&mut self, lost: &PageRef, page: i32, bounds: [f32; 4]) {
        let gone = self.select(|found, mark| found.is_none() && mark.page == *lost);
        let new = gone.iter().map(|(_, mark)| {
            let mut what = mark.what.clone();
            if let What::Stroke(Stroke {
                pdf: Some(PdfTarget { bounds: old, .. }),
                ..
            }) = &mut what
            {
                *old = bounds;
            }
            self.mark(page, what)
        });
        let new = new.collect();
        self.record(Change { gone, new });
    }
    pub fn discard_lost(&mut self) {
        let gone = self.select(|page, _| page.is_none());
        self.record(Change { gone, new: vec![] });
    }
    /// Takes the offered handwriting into this notebook, or notes that it does not belong here.
    pub fn answer(&mut self, path: &str, accept: bool) {
        let (yes, no) = std::mem::take(&mut self.offers)
            .into_iter()
            .partition(|o| o.path == path);
        self.offers = no;
        let yes: Vec<Offer> = yes;
        let marks = yes.into_iter().flat_map(|o| o.marks).collect();
        match accept {
            true => self.record(Change {
                gone: vec![],
                new: marks,
            }),
            // Undo would take the handwriting in, so this is not a step of the history.
            false => self.apply(&marks, &vec![]),
        }
    }

    /// What the user should know about this handwriting.
    pub fn notice(&self) -> Option<String> {
        let mut notes = vec![];
        let lost: usize = self.lost().values().sum();
        if lost > 0 {
            notes.push(format!(
                "ページを特定できない手書きが {lost} 本あります。置き先のページを右クリックしてください"
            ));
        }
        for offer in &self.offers {
            let n = offer.marks.len();
            notes.push(format!(
                "「{}」に書いた手書きが {n} 件あります。この PDF のものなら右クリックで取り込めます",
                offer.path
            ));
        }
        for file in &self.broken {
            notes.push(format!("手書きのファイルを読めません: {file}"));
        }
        (!notes.is_empty()).then(|| notes.join("\n"))
    }
}
/// Names sort by the time they were made, so lines keep the order they were written in.
fn new_id() -> String {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let random = glib::uuid_string_random();
    format!(
        "1-{:016x}-{}",
        now.unwrap_or_default().as_micros(),
        &random[..8]
    )
}
