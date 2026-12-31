//! The desk: its cards, the ink on it, and what each press and drag does.

use crate::{
    annotations::Id,
    contents::{self, Contents, PageRef},
    export,
    icons::{IconKind, draw_icon},
    ink::{PdfTarget, Stroke, compact},
    notebook::{Notebook, Shelf},
    pages::{PAGE_H, PAGE_W, Pages, on_canvas},
    pdf::Renderer,
    place::{Place, Source, copy_of, ext},
    stack::{Change, Sheet, Stack},
    view::{CameraAnim, MAX_ZOOM, MIN_ZOOM, Rect, View},
};
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

const WIDTH: f64 = 600.;
const HEIGHT: f64 = 770.;
const GAP: f64 = 28.;
/// Older versions scrolled through a PDF in one column with this step.
const SCROLLED_PAGE: f64 = WIDTH * 840. / PAGE_W;
/// How many sheets a stack shows behind its front page, and how far apart.
const SHEETS: i32 = 8;
const SHEET: (f64, f64) = (30., 26.);
/// How long a press or a drag must rest before it takes a page off or joins two stacks.
const HOLD: Duration = Duration::from_millis(500);
/// How long the sheets of a stack move when it turns, in seconds.
const TURN: f64 = 0.18;
/// Screen sizes. They stay the same at every zoom.
const STRIP: f64 = 30.;
const BUTTON: f64 = 28.;
const REACH: f64 = 16.;
const CLICK: f64 = 6.;

const DESK: gdk::RGBA = gdk::RGBA::new(0.102, 0.114, 0.137, 1.);
const TEXT: gdk::RGBA = gdk::RGBA::new(0.96, 0.965, 0.98, 0.9);
const FAINT: gdk::RGBA = gdk::RGBA::new(0.96, 0.965, 0.98, 0.3);
const DARK: gdk::RGBA = gdk::RGBA::new(0.13, 0.16, 0.19, 1.);
const ACCENT: gdk::RGBA = gdk::RGBA::new(1., 0.48, 0.39, 1.);

const GONE: &str = "資料が見つかりません";
const BROKEN: &str = "PDFを開けませんでした";

#[derive(Serialize, Deserialize, Clone)]
struct Card {
    /// The history finds a card by this number, since a card that moves comes to the top.
    #[serde(skip)]
    id: u64,
    #[serde(flatten)]
    item: Item,
    x: f64,
    y: f64,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(untagged)]
enum Item {
    Stack(Stack),
    File(File),
}
/// An image, a text, or a file that cannot be read.
#[derive(Serialize, Deserialize, Clone)]
struct File {
    source: Source,
    scroll: f64,
    #[serde(flatten)]
    old: OldPdf,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "compact")]
    ink: Vec<Stroke>,
    #[serde(skip)]
    stamp: Option<Stamp>,
    #[serde(skip)]
    kind: Kind,
}
/// How older versions saved a PDF. It becomes a stack as soon as the PDF can be read.
#[derive(Serialize, Deserialize, Clone, Default)]
struct OldPdf {
    /// The page on top, counted from 0. The first versions saved only `scroll`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<usize>,
    /// The state of the PDF that `page` counts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    near: Vec<String>,
    /// One page, not the whole PDF.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    single: bool,
}
#[derive(Serialize, Deserialize, Clone)]
struct Layout {
    cards: Vec<Card>,
    cx: f64,
    cy: f64,
    zoom: f64,
    #[serde(default = "default_height")]
    height: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "compact")]
    ink: Vec<Stroke>,
}
fn default_height() -> f64 {
    HEIGHT
}

#[derive(Clone, PartialEq)]
struct Stamp {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}
impl Stamp {
    fn new(path: PathBuf) -> Option<Self> {
        let m = path.metadata().ok()?;
        Some(Self {
            path,
            modified: m.modified().ok()?,
            len: m.len(),
        })
    }
}

#[derive(Clone)]
enum Kind {
    Image(gdk::Texture),
    Text(pango::Layout),
    Missing(&'static str),
}
impl Default for Kind {
    fn default() -> Self {
        Self::Missing(GONE)
    }
}
/// What a stack finds at the source of its pages.
struct Link {
    stamp: Option<Stamp>,
    error: Option<&'static str>,
}
/// Returns what is at `source` now, if that is not `known`.
fn look(place: &Place, source: &Source, known: Option<&Stamp>) -> Option<Option<Stamp>> {
    if known.is_some_and(|s| Stamp::new(s.path.clone()).as_ref() == Some(s)) {
        return None;
    }
    let found = source.resolve(place).and_then(Stamp::new);
    (known.is_some() || found.is_some()).then_some(found)
}
fn read(path: &Path, context: &pango::Context) -> Result<Kind, &'static str> {
    let bytes = fs::read(path).map_err(|_| "資料を読み込めませんでした")?;
    let bytes = glib::Bytes::from_owned(bytes);
    if let Ok(image) = gdk::Texture::from_bytes(&bytes) {
        return Ok(Kind::Image(image));
    }
    // Pango cuts the text at the first NUL.
    let text = std::str::from_utf8(&bytes)
        .ok()
        .filter(|t| !t.contains('\0'))
        .ok_or("この形式は表示できません")?;
    let layout = pango::Layout::new(context);
    layout.set_text(text);
    layout.set_font_description(Some(&pango::FontDescription::from_string("Sans 12")));
    layout.set_width(530 * pango::SCALE);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_line_spacing(1.23);
    Ok(Kind::Text(layout))
}
/// The size of an image on the desk. It does not depend on the window, so ink stays in place.
fn image_size(w: i32, h: i32) -> (f64, f64) {
    let scale = (WIDTH / w as f64).min(1400. / h as f64);
    (w as f64 * scale, h as f64 * scale)
}

struct Doc {
    stamp: Stamp,
    source: export::Source,
    pages: Pages,
    contents: Contents,
    /// The handwriting on the PDF. It belongs to the PDF, so every desk shows it.
    notes: Result<Notebook, String>,
}
impl Doc {
    /// The page of a sheet. None if the PDF does not have it any more.
    fn page(&self, sheet: &Sheet) -> Option<usize> {
        let PageRef { at, page, .. } = &sheet.page;
        let here = *at == self.contents.layout && *page < self.contents.pages.len();
        here.then_some(*page)
    }
}
/// The bounds of a sheet in PDF units. A page that cannot be read is as large as a Letter page.
fn bounds_in(doc: Option<&Doc>, sheet: &Sheet) -> [f32; 4] {
    let bounds = doc.and_then(|d| Some(d.contents.bounds[d.page(sheet)?]));
    bounds.unwrap_or([0., 0., PAGE_W as f32, PAGE_H as f32])
}
/// The size of a page on the desk. A Letter page is `WIDTH` wide.
fn page_size(bounds: [f32; 4]) -> (f64, f64) {
    let [x0, y0, x1, y1] = bounds.map(f64::from);
    ((x1 - x0) * WIDTH / PAGE_W, (y1 - y0) * WIDTH / PAGE_W)
}

/// One step of the history. Cards have the number `Card::id`.
enum Edit {
    /// The PDF keeps the step in its own notebook.
    Pdf(PathBuf),
    Ink(Option<u64>, Stroke),
    Clear(Option<u64>, Vec<Stroke>),
    /// Cards that came to the desk, left it, or got other pages. A card can be on both sides.
    Swap {
        gone: Vec<Card>,
        new: Vec<Card>,
    },
    Move(u64, (f64, f64), (f64, f64)),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    /// Moves the desk, wherever the drag starts.
    Pan,
    Hand,
    Note,
    Pdf,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Previous,
    Next,
    Export,
    Close,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Desk,
    Slider(usize),
    Title(usize),
    Button(usize, Action),
    Body(usize),
}

struct Writing {
    card: Option<usize>,
    stroke: Stroke,
    /// PDF ink stops where it leaves the page.
    stopped: bool,
}
enum Grab {
    None,
    /// A press on a card that did not move yet. If it rests, it takes the front page off.
    Hold {
        card: usize,
        title: bool,
        at: (f64, f64),
        since: Instant,
    },
    Pan {
        at: (f64, f64),
        from: (f64, f64),
    },
    Drag(Drag),
    Slide(usize),
    Press(usize, Action),
    Write(Writing),
}
/// The last card of the desk moves with the pointer.
struct Drag {
    /// Where the pointer and the card were.
    at: (f64, f64),
    from: (f64, f64),
    /// The size of the card.
    size: (f64, f64),
    /// The stack that this page was taken off, as it was before.
    stack: Option<Card>,
    /// Whether the page was already beside that stack. Until then it still belongs there.
    away: bool,
    /// Where the pointer rests, and since when.
    rest: ((f64, f64), Instant),
    /// The stack that takes this one in when the pointer lets go.
    onto: Option<u64>,
}
/// The sheets of a stack that move because it turned.
struct Turning {
    card: u64,
    /// How deep the front sheet was when it started to move.
    from: f64,
    started: Instant,
}
pub enum Command {
    Hide(PathBuf, Id),
    ClearNotes(PathBuf),
    ClearInk(Option<u64>),
    /// Puts the handwriting of a lost page on this page.
    Rescue(PathBuf, PageRef, i32),
    DiscardLost(PathBuf),
    /// Takes the handwriting of another PDF in, or refuses it.
    Answer(PathBuf, String, bool),
}

/// A desk as it was read from the disk.
pub struct Opened {
    pub place: Place,
    pub file: PathBuf,
    base: Option<Vec<u8>>,
    layout: Layout,
}
impl Opened {
    pub fn read(root: &Path, desk: &Path) -> Result<Self, String> {
        let (place, file) = Place::open(root, desk)?;
        let base = match fs::read(&file) {
            Ok(v) => Some(v),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        let layout: Layout = match &base {
            Some(v) => serde_json::from_slice(v).map_err(|e| e.to_string())?,
            None => Layout {
                cx: WIDTH / 2.,
                cy: HEIGHT / 2.,
                zoom: 1.,
                height: HEIGHT,
                cards: vec![],
                ink: vec![],
            },
        };
        if !(MIN_ZOOM..=MAX_ZOOM).contains(&layout.zoom)
            || !(HEIGHT..=1400.).contains(&layout.height)
        {
            return Err("倍率が不正です".into());
        }
        Ok(Self {
            place,
            file,
            base,
            layout,
        })
    }
}

pub struct Desk {
    pub place: Place,
    file: PathBuf,
    base: Option<Vec<u8>>,
    layout: Layout,
    changed: bool,
    unsaved: bool,
    cards: u64,
    /// Where the pages of the stacks come from.
    links: HashMap<Rc<Source>, Link>,
    docs: HashMap<PathBuf, Doc>,
    /// Every state of a PDF that was read in this session.
    states: HashMap<String, contents::Pages>,
    /// Where the notebooks of the PDFs are.
    shelf: Shelf,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    context: pango::Context,
    size: (f64, f64),
    anim: Option<CameraAnim>,
    dirty: bool,
    grab: Grab,
    wheel: f64,
    turning: Option<Turning>,
    /// The stack whose slider is in use. It shows the number of its page there.
    slider: Option<u64>,
    pub selected: Option<(usize, Id)>,
    pub message: String,
}

impl Desk {
    pub fn new(desk: Opened, data: PathBuf, context: pango::Context) -> Self {
        let mut d = Self {
            shelf: Shelf::new(&desk.place, &data),
            place: desk.place,
            file: desk.file,
            base: desk.base,
            layout: desk.layout,
            changed: false,
            unsaved: false,
            cards: 0,
            links: HashMap::new(),
            docs: HashMap::new(),
            states: HashMap::new(),
            undo: vec![],
            redo: vec![],
            context,
            size: (0., 0.),
            anim: None,
            dirty: true,
            grab: Grab::None,
            wheel: 0.,
            turning: None,
            slider: None,
            selected: None,
            message: String::new(),
        };
        for i in 0..d.layout.cards.len() {
            d.layout.cards[i].id = d.number();
        }
        d.read_files();
        d
    }

    // --- Files ---

    pub fn save(&mut self) -> Result<(), String> {
        self.save_notes()?;
        if !self.changed {
            return Ok(());
        }
        let sheets = self.stacks().flat_map(|(_, s)| s.sheets());
        let used: HashSet<_> = sheets.map(|s| &s.page.at).collect();
        for (at, pages) in &self.states {
            if used.contains(at) {
                self.shelf.keep(at, pages)?;
            }
        }
        let bytes = serde_json::to_vec_pretty(&self.layout).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(self.file.parent().unwrap())
            .map_err(|e| e.to_string())?;
        tmp.write_all(&bytes)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        let disk = match fs::read(&self.file) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        if disk != self.base {
            let copy = copy_of(&self.file);
            tmp.persist_noclobber(&copy).map_err(|e| e.to_string())?;
            self.file = copy;
            self.say("別の端末で配置が変わったため、今の配置は別の机に保存しました");
        } else {
            tmp.persist(&self.file).map_err(|e| e.to_string())?;
        }
        self.base = Some(bytes);
        self.changed = false;
        Ok(())
    }
    fn save_notes(&mut self) -> Result<(), String> {
        for doc in self.docs.values_mut() {
            if let Ok(notes) = &mut doc.notes {
                notes.save().map_err(|e| {
                    eprintln!("保存失敗: {e}");
                    "PDFの手書きを保存できません。空き容量と書き込み権限を確認してください"
                })?;
            }
        }
        Ok(())
    }
    /// Saves, and shows a failure until a later save works.
    pub fn autosave(&mut self) {
        match self.save() {
            Err(e) => {
                self.say(&e);
                self.unsaved = true;
            }
            Ok(()) if std::mem::take(&mut self.unsaved) => self.say(""),
            Ok(()) => {}
        }
    }
    /// What the user should know now.
    pub fn notice(&self) -> String {
        let mut notes = vec![];
        if !self.message.is_empty() {
            notes.push(self.message.clone());
        }
        for (path, doc) in &self.docs {
            if let Some(notice) = doc.notes.as_ref().ok().and_then(|n| n.notice()) {
                notes.push(format!("{}: {notice}", title(path)));
            }
        }
        notes.join("\n")
    }
    pub fn say(&mut self, text: &str) {
        if self.message != text {
            self.message = text.into();
            self.dirty = true;
        }
    }

    /// Reads the files that are new on the desk or changed on the disk.
    fn read_files(&mut self) {
        let mut pdfs = vec![];
        for card in &mut self.layout.cards {
            let Item::File(file) = &mut card.item else {
                continue;
            };
            let Some(stamp) = look(&self.place, &file.source, file.stamp.as_ref()) else {
                continue;
            };
            self.dirty = true;
            match &stamp {
                Some(stamp) if ext(&stamp.path) == "pdf" => pdfs.push((card.id, stamp.clone())),
                Some(stamp) => {
                    let kind = read(&stamp.path, &self.context);
                    file.kind = kind.unwrap_or_else(Kind::Missing);
                }
                None => file.kind = Kind::default(),
            }
            file.stamp = stamp;
        }
        pdfs.retain(|(id, stamp)| {
            let error = self.open_pdf(stamp).err();
            let i = self.index(*id).unwrap();
            if let (Some(error), Item::File(file)) = (error, &mut self.layout.cards[i].item) {
                file.kind = Kind::Missing(error);
            }
            error.is_none()
        });
        // The pages that lie alone come first. The rest of the PDF is what they leave over.
        for (id, _) in &pdfs {
            let card = self.index(*id).map(|i| &mut self.layout.cards[i]);
            if let Some(Card { item, .. }) = card {
                if let Item::File(File { source, old, .. }) = item {
                    if old.single {
                        let page = PageRef {
                            at: old.at.clone().unwrap_or_default(),
                            page: old.page.unwrap_or(0),
                            near: old.near.clone(),
                        };
                        let source = Rc::new(source.clone());
                        let sheets = vec![Sheet { source, page }];
                        *item = Item::Stack(Stack::new(sheets, 0).unwrap());
                    }
                }
            }
        }
        self.read_pdfs();
        if !pdfs.is_empty() {
            self.keep_each_page_once();
        }
        for (id, stamp) in pdfs {
            let Some(i) = self.index(id) else { continue };
            let Item::File(file) = &self.layout.cards[i].item else {
                continue;
            };
            let contents = &self.docs[&stamp.path].contents;
            let source = Rc::new(file.source.clone());
            let front = self.old_page(file, contents);
            let free = self.free_pages(&stamp.path);
            let top = free.partition_point(|page| *page < front);
            let sheets = free.into_iter().map(|page| Sheet {
                source: source.clone(),
                page: contents.refer(page),
            });
            match Stack::new(sheets.collect(), top) {
                Some(stack) => self.layout.cards[i].item = Item::Stack(stack),
                None => drop(self.layout.cards.remove(i)),
            }
            let (stamp, error) = (Some(stamp), None);
            self.links.insert(source, Link { stamp, error });
        }
    }
    /// The page that an older version showed.
    fn old_page(&self, file: &File, now: &Contents) -> usize {
        let OldPdf { page, at, near, .. } = &file.old;
        let find = |at: &String| {
            let reference = PageRef {
                at: at.clone(),
                page: page.unwrap_or(0),
                near: near.clone(),
            };
            now.find(&reference, &self.state(at)?)
        };
        let scrolled = ((file.scroll + self.layout.height / 2.) / SCROLLED_PAGE) as usize;
        let page = at.as_ref().and_then(find).or(*page).unwrap_or(scrolled);
        page.min(now.pages.len() - 1)
    }
    /// The pages of a PDF that are not on the desk.
    fn free_pages(&self, path: &Path) -> Vec<usize> {
        let stacks = self.stacks().flat_map(|(_, s)| s.sheets());
        let used: HashSet<_> = stacks
            .filter(|s| self.pdf(&s.source).is_some_and(|(p, _)| p == path))
            .filter_map(|s| self.page_of(s))
            .collect();
        let all = 0..self.docs[path].contents.pages.len();
        all.filter(|page| !used.contains(page)).collect()
    }
    /// In older versions, a page could lie on the desk several times.
    fn keep_each_page_once(&mut self) {
        let mut seen = HashSet::new();
        for card in std::mem::take(&mut self.layout.cards) {
            let item = match card.item {
                Item::Stack(stack) => stack
                    .retain(|sheet| {
                        let path = self.pdf(&sheet.source).map(|(path, _)| path.clone());
                        let page = path.zip(self.page_of(sheet));
                        page.is_none_or(|page| seen.insert(page))
                    })
                    .map(Item::Stack),
                file => Some(file),
            };
            if let Some(item) = item {
                self.layout.cards.push(Card { item, ..card });
            }
        }
    }
    /// Opens the PDFs of the stacks and brings the pages to their current state.
    fn read_pdfs(&mut self) {
        let mut sources: Vec<Rc<Source>> = vec![];
        for (_, stack) in self.stacks() {
            for sheet in stack.sheets() {
                if sources.last() != Some(&sheet.source) && !sources.contains(&sheet.source) {
                    sources.push(sheet.source.clone());
                }
            }
        }
        // The history can bring these back.
        let others = self.links.keys().filter(|s| !sources.contains(s));
        let others: Vec<_> = others.cloned().collect();
        sources.extend(others);
        let mut changed = vec![];
        for source in sources {
            let link = self.links.get(&source);
            let known = link.and_then(|l| l.stamp.as_ref());
            let stamp = match look(&self.place, &source, known) {
                Some(stamp) => stamp,
                None if link.is_none() => None,
                None => continue,
            };
            let error = match &stamp {
                Some(stamp) => self.open_pdf(stamp).err(),
                None => Some(GONE),
            };
            if let (Some(stamp), None) = (&stamp, error) {
                if !changed.contains(&stamp.path) {
                    changed.push(stamp.path.clone());
                }
            }
            self.links.insert(source, Link { stamp, error });
            self.dirty = true;
        }
        for path in changed {
            self.renew(&path);
        }
    }
    /// Brings the pages of a PDF to its current state, on the desk and in the history.
    fn renew(&mut self, path: &Path) {
        let leads_here = |link: &Link| link.stamp.as_ref().is_some_and(|s| s.path == path);
        let links = self.links.iter().filter(|(_, link)| leads_here(link));
        let sources: Vec<_> = links.map(|(source, _)| source.clone()).collect();
        let of = |source: &Source| sources.iter().any(|s| **s == *source);

        // Most pages count in the same state. Only a page that was gone can have an older one.
        let sheets = self.all_stacks().flat_map(|s| s.sheets());
        let pages: HashSet<_> = sheets
            .filter(|s| of(&s.source))
            .map(|s| s.page.clone())
            .collect();
        let mut states = HashMap::<&String, (usize, HashMap<usize, Vec<String>>)>::new();
        for PageRef { at, page, near } in &pages {
            let (count, marked) = states.entry(at).or_default();
            *count += 1;
            if !near.is_empty() {
                marked.insert(*page, near.clone());
            }
        }
        let most = states.iter().max_by_key(|(at, (count, _))| (*count, *at));
        let Some((main, (_, near))) = most else {
            return;
        };
        let now = self.docs[path].contents.clone();
        let count = now.pages.len();
        let then = self.state(main);
        let to = match &then {
            Some(then) => now.follow(then, near),
            None => (0..count).map(Some).collect(),
        };
        let mut new: HashSet<usize> = (0..count).collect();
        for page in to.iter().flatten() {
            new.remove(page);
        }
        let mut back = HashMap::new();
        for page in pages.iter().filter(|page| page.at != **main) {
            let found = self.state(&page.at).and_then(|then| now.find(page, &then));
            if let Some(found) = found.filter(|page| new.remove(page)) {
                back.insert(page, found);
            }
        }
        let mut new: Vec<_> = new.into_iter().filter(|_| then.is_some()).collect();
        new.sort();
        let change = Change {
            at: &now.layout,
            pages: (0..count).map(|page| now.refer(page)).collect(),
            to: Box::new(|page| match page.at == **main {
                true => to.get(page.page).copied().flatten(),
                false => back.get(page).copied(),
            }),
            new,
        };
        for stack in self.all_stacks() {
            stack.renew(of, &change);
        }
        self.selected = None;
        self.turning = None;
        self.dirty = true;
    }
    /// The pages of a PDF in one of its states.
    fn state(&self, at: &str) -> Option<contents::Pages> {
        let known = self.states.get(at).cloned();
        known.or_else(|| self.shelf.layout(at))
    }
    fn open_pdf(&mut self, stamp: &Stamp) -> Result<(), &'static str> {
        let path = &stamp.path;
        if self.docs.get(path).is_none_or(|d| d.stamp != *stamp) {
            let source = export::Source::new(path).map_err(|_| BROKEN)?;
            let mut pages = Pages::new(Renderer::open(path).map_err(|_| BROKEN)?);
            let contents = Contents::read(path).map_err(|_| BROKEN)?;
            if contents.pages.is_empty() {
                return Err(BROKEN);
            }
            let state = (contents.layout.clone(), contents.pages.clone());
            self.states.extend([state]);
            let old = self.docs.remove(path).and_then(|d| d.notes.ok());
            let notes = self.open_notes(path, &contents, old);
            if let Ok(notes) = &notes {
                pages.set_hidden(&notes.hidden);
            }
            let doc = Doc {
                stamp: stamp.clone(),
                source,
                pages,
                contents,
                notes,
            };
            self.docs.insert(path.clone(), doc);
        }
        Ok(())
    }
    /// Opens the notebook of a PDF. `old` is the one that was open before the PDF changed.
    fn open_notes(
        &mut self,
        path: &Path,
        contents: &Contents,
        old: Option<Notebook>,
    ) -> Result<Notebook, String> {
        if let Some(mut notes) = old {
            if notes.id == Notebook::name(&self.shelf, path, contents) {
                notes.update(contents.clone());
                return Ok(notes);
            }
        }
        // Another PDF can have taken the place of this one, and its notebook with it.
        let name = Notebook::name(&self.shelf, path, contents);
        let same = |d: &Doc| d.notes.as_ref().is_ok_and(|n| n.id == name);
        let replaced = self.docs.iter().find(|(_, d)| same(d));
        let replaced = replaced.map(|(p, d)| (p.clone(), d.contents.clone()));
        if let Some((other, _)) = &replaced {
            self.save_notes()?;
            self.docs.get_mut(other).unwrap().notes = Err(String::new());
        }
        let notes = self.start_notes(path, contents);
        if let Some((other, contents)) = replaced {
            let notes = self.start_notes(&other, &contents);
            self.docs.get_mut(&other).unwrap().notes = notes;
        }
        notes
    }
    fn start_notes(&mut self, path: &Path, contents: &Contents) -> Result<Notebook, String> {
        for steps in [&mut self.undo, &mut self.redo] {
            steps.retain(|e| !matches!(e, Edit::Pdf(p) if p == path));
        }
        match Notebook::open(&self.shelf, path, contents.clone()) {
            Ok(notes) => {
                // The notebook remembers its history, so undo goes on where the last session ended.
                for (steps, n) in [
                    (&mut self.undo, notes.store.undo.len()),
                    (&mut self.redo, notes.store.redo.len()),
                ] {
                    steps.splice(0..0, (0..n).map(|_| Edit::Pdf(path.into())));
                }
                Ok(notes)
            }
            Err(e) => {
                let e = format!("PDFの手書きを開けませんでした。{e}");
                self.say(&e);
                Err(e)
            }
        }
    }
    /// Reads the files again that changed on the disk.
    pub fn refresh(&mut self) {
        if self.busy() {
            return;
        }
        self.read_files();
        let paths: Vec<_> = self.docs.keys().cloned().collect();
        for path in paths {
            let doc = self.docs.get_mut(&path).unwrap();
            if !doc.notes.as_mut().is_ok_and(|notes| notes.refresh()) {
                continue;
            }
            self.dirty = true;
            // The handwriting that arrived can belong to this PDF under another name.
            if doc.notes.as_ref().is_ok_and(|notes| notes.is_empty()) {
                let mut doc = self.docs.remove(&path).unwrap();
                doc.notes = self.open_notes(&path, &doc.contents, doc.notes.ok());
                self.docs.insert(path.clone(), doc);
            }
            self.show_hidden();
        }
    }

    // --- Cards ---

    /// A number for a new card.
    fn number(&mut self) -> u64 {
        self.cards += 1;
        self.cards
    }
    fn index(&self, id: u64) -> Option<usize> {
        self.layout.cards.iter().position(|c| c.id == id)
    }
    fn file(&self, i: usize) -> Option<&File> {
        match &self.layout.cards[i].item {
            Item::File(file) => Some(file),
            Item::Stack(_) => None,
        }
    }
    fn stack(&self, i: usize) -> Option<&Stack> {
        match &self.layout.cards[i].item {
            Item::Stack(stack) => Some(stack),
            Item::File(_) => None,
        }
    }
    fn stack_mut(&mut self, i: usize) -> Option<&mut Stack> {
        match &mut self.layout.cards[i].item {
            Item::Stack(stack) => Some(stack),
            Item::File(_) => None,
        }
    }
    fn stacks(&self) -> impl Iterator<Item = (usize, &Stack)> {
        (0..self.layout.cards.len()).filter_map(|i| Some((i, self.stack(i)?)))
    }
    /// The stacks on the desk and in the history.
    fn all_stacks(&mut self) -> impl Iterator<Item = &mut Stack> {
        let past = self.undo.iter_mut().chain(&mut self.redo);
        let past = past.filter_map(|edit| match edit {
            Edit::Swap { gone, new } => Some(gone.iter_mut().chain(new)),
            _ => None,
        });
        let cards = self.layout.cards.iter_mut().chain(past.flatten());
        cards.filter_map(|card| match &mut card.item {
            Item::Stack(stack) => Some(stack),
            Item::File(_) => None,
        })
    }
    /// Brings a card to the top, so that nothing hides it.
    fn raise(&mut self, i: usize) {
        let card = self.layout.cards.remove(i);
        self.layout.cards.push(card);
        self.selected = None;
        self.touch();
    }
    /// Puts a file to the right of everything on the desk.
    pub fn add(&mut self, path: PathBuf) {
        let cards = 0..self.layout.cards.len();
        let ends = cards.map(|i| self.extent(i).right() + GAP);
        let x = ends.fold(0., f64::max);
        if self.insert(path, |_| (x, 0.)).is_some() {
            self.fit()
        }
    }
    /// Puts files side by side, the first one under the pointer.
    pub fn add_at(&mut self, paths: impl Iterator<Item = PathBuf>, x: f64, y: f64) {
        let (x, y) = self.view().world(x, y);
        let mut left = None;
        for path in paths {
            let corner = |width| (left.unwrap_or(x - width / 2.), y);
            if let Some(i) = self.insert(path, corner) {
                left = Some(self.extent(i).right() + GAP);
            }
        }
    }
    /// Puts a file on the desk, or shows it if it is there already. `corner` gets the width of
    /// the new card and returns its place. Returns the new card.
    fn insert(&mut self, path: PathBuf, corner: impl Fn(f64) -> (f64, f64)) -> Option<usize> {
        let source = match Source::new(&self.place, &path) {
            Ok(s) => s,
            Err(e) => {
                self.say(&e);
                return None;
            }
        };
        self.say("");
        // A Library file can be on the desk with either base.
        let path = source.resolve(&self.place);
        let same = |i: &usize| {
            let file = self.file(*i);
            file.is_some_and(|f| f.source.resolve(&self.place) == path)
        };
        if let Some(i) = (0..self.layout.cards.len()).find(same) {
            self.show(i);
            return None;
        }
        let id = self.number();
        let item = Item::File(File {
            source,
            scroll: 0.,
            old: OldPdf::default(),
            ink: vec![],
            stamp: None,
            kind: Kind::default(),
        });
        self.layout.cards.push(Card {
            id,
            item,
            x: 0.,
            y: 0.,
        });
        self.read_files();
        let Some(i) = self.index(id) else {
            // Every page of the PDF is on the desk already.
            let of = |s: &&Sheet| self.pdf(&s.source).map(|(path, _)| path) == path.as_ref();
            let count = |(_, stack): &(usize, &Stack)| stack.sheets().iter().filter(of).count();
            if let Some((i, _)) = self.stacks().max_by_key(count) {
                self.show(i);
            }
            return None;
        };
        self.place(id, corner(self.rect(i).w));
        let new = vec![self.layout.cards[i].clone()];
        self.record(Edit::Swap { gone: vec![], new });
        Some(i)
    }
    /// Brings a card to the middle of the window.
    fn show(&mut self, i: usize) {
        let r = self.rect(i);
        (self.layout.cx, self.layout.cy) = (r.x + r.w / 2., r.y + r.h / 2.);
        self.touch();
    }
    /// The PDF at a source, if it can be read.
    fn pdf(&self, source: &Source) -> Option<(&PathBuf, &Doc)> {
        let link = self.links.get(source).filter(|l| l.error.is_none())?;
        self.docs.get_key_value(&link.stamp.as_ref()?.path)
    }
    /// The page of a sheet. None if the PDF cannot be read or does not have the page any more.
    fn page_of(&self, sheet: &Sheet) -> Option<usize> {
        self.pdf(&sheet.source)?.1.page(sheet)
    }
    fn bounds_of(&self, sheet: &Sheet) -> [f32; 4] {
        bounds_in(self.pdf(&sheet.source).map(|(_, doc)| doc), sheet)
    }
    /// The PDF of the front page of a stack.
    fn doc(&self, i: usize) -> Option<(&PathBuf, &Doc)> {
        self.pdf(&self.stack(i)?.front().source)
    }
    /// The front page of a stack.
    fn page(&self, i: usize) -> Option<i32> {
        let page = self.page_of(self.stack(i)?.front())?;
        Some(page as i32)
    }

    // --- Turning pages ---

    /// Brings a sheet to the front of its stack. `by` is the way that the stack turns.
    fn turn_to(&mut self, i: usize, place: usize, by: i32) {
        let from = self.shift(i) + by.signum() as f64;
        let id = self.layout.cards[i].id;
        let Some(stack) = self.stack_mut(i) else {
            return;
        };
        if stack.top() != place {
            stack.turn_to(place);
            self.turning = Some(Turning {
                card: id,
                from: from.clamp(-1., 1.),
                started: Instant::now(),
            });
            self.selected = None;
            self.touch();
        }
    }
    /// How deep the front sheet of a stack still is while the stack turns.
    fn shift(&self, i: usize) -> f64 {
        let turning = self.turning.as_ref();
        let Some(t) = turning.filter(|t| t.card == self.layout.cards[i].id) else {
            return 0.;
        };
        let left = 1. - (t.started.elapsed().as_secs_f64() / TURN).min(1.);
        t.from * left.powi(3)
    }
    /// The nearest page before or after the front page that is on the desk: its card and its
    /// place there. The order is the one of the PDF, also when its pages lie apart.
    fn neighbour(&self, i: usize, by: i32) -> Option<(usize, usize)> {
        let front = self.stack(i)?.front();
        let (path, here) = (self.pdf(&front.source)?.0, front.page.page);
        // Every frame asks this for all pages on the desk, so each source is looked up only once.
        let same = |s: &&Rc<Source>| self.pdf(s).is_some_and(|(p, _)| p == path);
        let sources: Vec<_> = self.links.keys().filter(same).collect();
        let mut best: Option<(usize, (usize, usize))> = None;
        for (i, stack) in self.stacks() {
            for (place, sheet) in stack.sheets().iter().enumerate() {
                let page = sheet.page.page;
                let nearer = match by > 0 {
                    true => page > here && best.is_none_or(|(b, _)| page < b),
                    false => page < here && best.is_none_or(|(b, _)| page > b),
                };
                if nearer && sources.contains(&&sheet.source) && self.page_of(sheet).is_some() {
                    best = Some((page, (i, place)));
                    if page.abs_diff(here) == 1 {
                        return Some((i, place));
                    }
                }
            }
        }
        best.map(|(_, found)| found)
    }
    /// Shows the page before or after the front page, wherever it lies.
    fn step(&mut self, i: usize, by: i32) {
        let Some((to, place)) = self.neighbour(i, by) else {
            return;
        };
        self.turn_to(to, place, by);
        if to != i {
            // The page comes to where the other one was, so the button stays under the pointer.
            let (a, b, mut v) = (self.rect(i), self.rect(to), self.view());
            v.x += (a.x - b.x) * v.z;
            v.y += (a.y - b.y) * v.z;
            self.raise(to);
            self.animate(v, 0.25);
        }
    }
    /// Shows the page before or after the one in the middle of the window.
    pub fn turn(&mut self, by: i32) {
        if self.busy() {
            return;
        }
        // The page that is still on its way to the middle counts.
        if let Some(anim) = self.anim.take() {
            self.set_view(anim.target);
        }
        if let Hit::Body(i) = self.hit(self.size.0 / 2., self.size.1 / 2.) {
            self.step(i, by);
        }
    }
    /// Stops the camera. A press on something that is still on its way there reaches it.
    fn land(&mut self, x: f64, y: f64) {
        let Some(anim) = self.anim.take() else { return };
        let now = self.view();
        self.set_view(anim.target);
        if !matches!(self.hit(x, y), Hit::Button(..)) {
            self.set_view(now);
        }
    }

    // --- Geometry ---

    fn rect(&self, i: usize) -> Rect {
        let c = &self.layout.cards[i];
        let (w, h) = match &c.item {
            Item::Stack(stack) => page_size(self.bounds_of(stack.front())),
            Item::File(file) => match &file.kind {
                Kind::Image(image) => image_size(image.width(), image.height()),
                _ => (WIDTH, self.layout.height),
            },
        };
        Rect::new(c.x, c.y, w, h)
    }
    /// The number of sheets behind the front page.
    fn sheets(&self, i: usize) -> i32 {
        let sheets = self.stack(i).map_or(1, |s| s.sheets().len());
        (sheets as i32 - 1).min(SHEETS)
    }
    /// The places of the sheets in sight and how deep they lie, the deepest first. While the
    /// stack turns, one sheet leaves in front, and one comes in at the back.
    fn layers(&self, i: usize) -> Vec<(usize, f64)> {
        let Some(stack) = self.stack(i) else {
            return vec![];
        };
        let (n, shift) = (self.sheets(i), self.shift(i));
        let sheets = (-1..=n + 1).rev();
        let sheets = sheets.map(|k| (stack.below(k), k as f64 + shift));
        let seen = |(_, depth): &(usize, f64)| -1. < *depth && *depth < n as f64 + 1.;
        sheets.filter(seen).collect()
    }
    /// The largest width and height in a stack.
    fn largest(&self, stack: &Stack) -> (f64, f64) {
        let sheets = stack.sheets();
        let sizes = sheets
            .chunk_by(|a, b| Rc::ptr_eq(&a.source, &b.source))
            .flat_map(|run| {
                // Every frame asks this for all sheets, so a source is looked up once per run.
                let doc = self.pdf(&run[0].source).map(|(_, doc)| doc);
                run.iter()
                    .map(move |sheet| page_size(bounds_in(doc, sheet)))
            });
        sizes.fold((0., 0.), |a, b| (a.0.max(b.0), a.1.max(b.1)))
    }
    /// The card with every sheet of its stack.
    fn extent(&self, i: usize) -> Rect {
        let (r, n) = (self.rect(i), self.sheets(i) as f64);
        let (w, h) = self.stack(i).map_or((r.w, r.h), |s| self.largest(s));
        Rect::new(r.x, r.y, w + n * SHEET.0, h + n * SHEET.1)
    }
    fn scroll_limit(&self, i: usize) -> f64 {
        match self.file(i).map(|f| &f.kind) {
            Some(Kind::Text(t)) => (t.pixel_size().1 as f64 + 70. - self.layout.height).max(0.),
            _ => 0.,
        }
    }
    fn scrolled(&self, i: usize) -> f64 {
        let scroll = self.file(i).map_or(0., |f| f.scroll);
        scroll.min(self.scroll_limit(i))
    }
    pub fn view(&self) -> View {
        let l = &self.layout;
        View::centered_on(l.cx, l.cy, l.zoom, self.size.0, self.size.1)
    }
    fn set_view(&mut self, v: View) {
        (self.layout.cx, self.layout.cy) = v.world(self.size.0 / 2., self.size.1 / 2.);
        self.layout.zoom = v.z;
        self.touch();
    }
    fn touch(&mut self) {
        self.changed = true;
        self.dirty = true;
    }
    /// Maps the ink of a card, or of the desk, to the screen.
    fn frame(&self, card: Option<usize>) -> View {
        let v = self.view();
        let Some(i) = card else { return v };
        let r = v.screen(self.rect(i));
        match self.stack(i) {
            Some(stack) => page_frame(r, self.bounds_of(stack.front())),
            None => View {
                x: r.x,
                y: r.y - self.scrolled(i) * v.z,
                z: v.z,
            },
        }
    }
    /// The title strip above a card. It stays in the window while its card does.
    fn strip(&self, i: usize) -> (Rect, Vec<(Action, Rect)>) {
        let r = self.view().screen(self.rect(i));
        let (left, right) = (r.x.max(0.), r.right().min(self.size.0));
        let (x, w) = if right - left >= 120. {
            (left, right - left)
        } else {
            (r.x, r.w.max(44.))
        };
        let y = (r.y - STRIP).max(0.).min(r.bottom() - 2. * STRIP);
        let area = Rect::new(x, y.max(r.y - STRIP), w, STRIP);
        let mut actions = vec![Action::Close];
        if let Some((_, d)) = self.doc(i) {
            let mut ink = d.notes.iter().flat_map(|n| n.strokes());
            if ink.any(|(_, s)| s.pdf.is_some()) {
                actions.push(Action::Export);
            }
            if d.pages.pdf.pages > 1 {
                actions.extend([Action::Next, Action::Previous]);
            }
        }
        if area.w < actions.len() as f64 * BUTTON + 30. {
            return (area, vec![]);
        }
        let mut x = area.right();
        let place = |action| {
            x -= BUTTON;
            (action, Rect::new(x, area.y, BUTTON, STRIP))
        };
        let buttons = actions.into_iter().map(place).collect();
        (area, buttons)
    }
    /// The two ends of the slider of a stack on the screen. It lies below the tallest page, so it
    /// stays under the pointer while the stack turns.
    fn slider(&self, i: usize) -> Option<[(f64, f64); 2]> {
        let n = self.sheets(i) as f64;
        let (c, v) = (&self.layout.cards[i], self.view());
        let bottom = c.y + self.largest(self.stack(i)?).1;
        let end = |k: f64| {
            let (x, y) = (c.x + k * SHEET.0 - 8., bottom + k * SHEET.1 + 24.);
            (v.x + x * v.z, v.y + y * v.z)
        };
        (n > 0.).then(|| [end(0.), end(n)])
    }
    fn slide(&mut self, i: usize, x: f64, y: f64) {
        let (Some([a, b]), Some(stack)) = (self.slider(i), self.stack(i)) else {
            return;
        };
        let place = along(a, b, x, y) * (stack.sheets().len() - 1) as f64;
        let place = place.round() as usize;
        let by = place as i32 - stack.top() as i32;
        self.turn_to(i, place, by);
        self.use_slider(Some(i));
    }
    fn use_slider(&mut self, i: Option<usize>) {
        let slider = i.map(|i| self.layout.cards[i].id);
        self.dirty |= self.slider != slider;
        self.slider = slider;
    }
    /// The pointer is here without a press.
    pub fn hover(&mut self, x: f64, y: f64) {
        if !self.busy() {
            let slider = match self.hit(x, y) {
                Hit::Slider(i) => Some(i),
                _ => None,
            };
            self.use_slider(slider);
        }
    }
    pub fn hit(&self, x: f64, y: f64) -> Hit {
        let v = self.view();
        for i in (0..self.layout.cards.len()).rev() {
            let (strip, buttons) = self.strip(i);
            if let Some((action, _)) = buttons.iter().find(|(_, r)| r.contains(x, y)) {
                return Hit::Button(i, *action);
            }
            if strip.contains(x, y) {
                return Hit::Title(i);
            }
            if v.screen(self.rect(i)).contains(x, y) {
                return Hit::Body(i);
            }
            if let Some([a, b]) = self.slider(i) {
                let t = along(a, b, x, y);
                let near = (a.0 + (b.0 - a.0) * t - x).hypot(a.1 + (b.1 - a.1) * t - y);
                if near <= REACH {
                    return Hit::Slider(i);
                }
            }
        }
        Hit::Desk
    }
    pub fn hint(&self, x: f64, y: f64) -> Option<String> {
        Some(match self.hit(x, y) {
            Hit::Slider(_) => "ホイールかドラッグでスタックをめくる".into(),
            Hit::Button(_, Action::Previous) => "前のページへ移る（PageUp）".into(),
            Hit::Button(_, Action::Next) => "次のページへ移る（PageDown）".into(),
            Hit::Button(_, Action::Export) => "PDFを書き出す".into(),
            Hit::Button(_, Action::Close) => "机から外す".into(),
            Hit::Title(i) => {
                let stamp = match &self.layout.cards[i].item {
                    Item::Stack(stack) => &self.links.get(&stack.front().source)?.stamp,
                    Item::File(file) => &file.stamp,
                };
                stamp.as_ref()?.path.to_string_lossy().into_owned()
            }
            _ => return None,
        })
    }

    // --- Camera ---

    pub fn resize(&mut self, w: f64, h: f64) {
        if self.size != (w, h) {
            self.size = (w, h);
            self.dirty = true;
        }
    }
    pub fn size(&self) -> (f64, f64) {
        self.size
    }
    pub fn zoom(&self) -> f64 {
        self.layout.zoom
    }
    /// Everything on the desk.
    pub fn bounds(&self) -> Option<Rect> {
        let cards = (0..self.layout.cards.len()).map(|i| self.extent(i));
        let ink = self.layout.ink.iter().map(|s| s.bounds());
        cards.chain(ink).reduce(Rect::union)
    }
    /// The cards for the minimap, and whether they have ink.
    pub fn overview(&self) -> impl Iterator<Item = (Rect, bool)> {
        (0..self.layout.cards.len()).map(|i| {
            let inked = match (self.file(i), self.doc(i)) {
                (Some(file), _) => !file.ink.is_empty(),
                (None, Some((_, d))) => {
                    let page = self.page(i);
                    let mut ink = d.notes.iter().flat_map(|n| n.strokes());
                    ink.any(|(p, _)| Some(p) == page)
                }
                (None, None) => false,
            };
            (self.rect(i), inked)
        })
    }
    fn animate(&mut self, target: View, duration: f64) {
        self.anim = Some(CameraAnim {
            start: self.view(),
            target,
            started: Instant::now(),
            duration,
        });
    }
    fn fit_view(&self) -> View {
        let (w, h) = self.size;
        let Some(b) = self.bounds() else {
            return View::centered_on(WIDTH / 2., HEIGHT / 2., 1., w, h);
        };
        // The title strips are above the cards and the dock is below them.
        let z = ((w - 56.) / b.w).min((h - 128.) / b.h).min(2.);
        let mut v = View::centered_on(b.x + b.w / 2., b.y + b.h / 2., z, w, h);
        v.y -= 14.;
        v
    }
    pub fn fit(&mut self) {
        // Before the first frame there is no window to fit into.
        if self.size.0 > 0. {
            self.animate(self.fit_view(), 0.24);
        }
    }
    /// Shows the whole card at this point, or the whole desk if it already fills the window.
    pub fn focus(&mut self, x: f64, y: f64) {
        let Hit::Body(i) = self.hit(x, y) else { return };
        let (w, h) = self.size;
        let r = self.rect(i);
        let z = ((w - 64.) / r.w).min((h - 116.) / r.h);
        let mut target = View::centered_on(r.x + r.w / 2., r.y + r.h / 2., z, w, h);
        target.y -= 16.;
        let now = self.view();
        let moved = (now.x - target.x).hypot(now.y - target.y);
        if (now.z / target.z - 1.).abs() < 0.05 && moved < 40. {
            target = self.fit_view();
        }
        self.animate(target, 0.25);
    }
    pub fn zoom_step(&mut self, factor: f64) {
        let mut v = self.anim.map_or_else(|| self.view(), |a| a.target);
        v.zoom(self.size.0 / 2., self.size.1 / 2., factor);
        self.animate(v, 0.17);
    }
    pub fn actual_size(&mut self) {
        let v = self.anim.map_or_else(|| self.view(), |a| a.target);
        self.zoom_step(1. / v.z);
    }
    pub fn center(&mut self, wx: f64, wy: f64) {
        self.anim = None;
        (self.layout.cx, self.layout.cy) = (wx, wy);
        self.touch();
    }
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let z = self.layout.zoom;
        self.center(self.layout.cx + dx / z, self.layout.cy + dy / z);
    }
    pub fn wheel(&mut self, x: f64, y: f64, dy: f64, zoom: bool) {
        if self.busy() {
            return;
        }
        match self.hit(x, y) {
            Hit::Slider(i) if !zoom => {
                self.wheel += dy;
                let by = self.wheel.trunc();
                self.wheel -= by;
                if let Some(stack) = self.stack(i) {
                    let place = stack.below(by as i32);
                    self.turn_to(i, place, by as i32);
                }
                self.use_slider(Some(i));
            }
            Hit::Body(i) if !zoom && self.scroll_limit(i) > 0. => {
                let to = self.scrolled(i) + dy * 74. / self.layout.zoom;
                let to = to.clamp(0., self.scroll_limit(i));
                if let Item::File(file) = &mut self.layout.cards[i].item {
                    file.scroll = to;
                }
                self.touch();
            }
            _ => {
                self.anim = None;
                let mut v = self.view();
                v.zoom(x, y, (-dy * 0.22).exp());
                self.set_view(v);
            }
        }
    }

    // --- Pointer and pen ---

    fn busy(&self) -> bool {
        !matches!(self.grab, Grab::None)
    }
    /// Whether the desk or a card moves with the pointer.
    pub fn moving(&self) -> bool {
        matches!(self.grab, Grab::Pan { .. } | Grab::Drag(_))
    }
    pub fn writing(&self) -> bool {
        matches!(self.grab, Grab::Write(_))
    }
    pub fn press(&mut self, x: f64, y: f64, tool: Tool, pressure: Option<f64>) {
        if self.busy() {
            return;
        }
        self.land(x, y);
        let at = (x, y);
        let hit = match tool {
            Tool::Pan => Hit::Desk,
            _ => self.hit(x, y),
        };
        let hold = |card, title| Grab::Hold {
            card,
            title,
            at,
            since: Instant::now(),
        };
        self.grab = match hit {
            Hit::Slider(i) => {
                self.slide(i, x, y);
                Grab::Slide(i)
            }
            Hit::Title(i) => hold(i, true),
            Hit::Button(i, action) => Grab::Press(i, action),
            Hit::Body(i) if tool == Tool::Hand => hold(i, false),
            Hit::Desk if matches!(tool, Tool::Pan | Tool::Hand) => self.pan_from(at),
            Hit::Body(i) => self.start_writing(Some(i), at, tool),
            Hit::Desk => self.start_writing(None, at, tool),
        };
        self.write(x, y, pressure);
    }
    fn pan_from(&self, at: (f64, f64)) -> Grab {
        let from = (self.layout.cx, self.layout.cy);
        Grab::Pan { at, from }
    }
    /// Starts to move the last card. `stack` is what it was taken off.
    fn drag_from(&self, at: (f64, f64), stack: Option<Card>) -> Grab {
        let r = self.rect(self.layout.cards.len() - 1);
        Grab::Drag(Drag {
            at,
            from: (r.x, r.y),
            size: (r.w, r.h),
            stack,
            away: false,
            rest: (at, Instant::now()),
            onto: None,
        })
    }
    /// Takes the front page off a stack. The only page of a stack is the stack itself.
    fn lift(&mut self, i: usize, at: (f64, f64)) {
        let before = self.layout.cards[i].clone();
        let page = self.stack_mut(i).and_then(Stack::lift);
        let stack = match page {
            Some(page) => {
                let id = self.number();
                let item = Item::Stack(page);
                self.layout.cards.push(Card { id, item, ..before });
                Some(before)
            }
            None => {
                self.raise(i);
                None
            }
        };
        self.turning = None;
        self.selected = None;
        self.grab = self.drag_from(at, stack);
        self.dirty = true;
    }
    /// The stack that the moving card lies on, if both can become one.
    fn target(&self, drag: &Drag) -> Option<u64> {
        let last = self.layout.cards.len() - 1;
        self.stack(last)?;
        let r = self.rect(last);
        // A large page can hardly get its middle onto a small one, so the other way counts, too.
        let on = |a: Rect, b: Rect| b.contains(a.x + a.w / 2., a.y + a.h / 2.);
        let near = |other: Rect| on(r, other) || on(other, r);
        let mut stacks = (0..last).rev().filter(|&i| self.stack(i).is_some());
        let i = stacks.find(|&i| near(self.rect(i)))?;
        let id = self.layout.cards[i].id;
        let own = drag.stack.as_ref().is_some_and(|s| s.id == id);
        (drag.away || !own).then_some(id)
    }
    /// Does what a press or a drag does after it has rested.
    fn rest(&mut self) {
        match &self.grab {
            &Grab::Hold {
                card, at, since, ..
            } if since.elapsed() >= HOLD => self.lift(card, at),
            Grab::Drag(_) => self.aim(),
            _ => {}
        }
    }
    /// Offers to join two stacks as soon as the drag rests, until it leaves the lower one.
    fn aim(&mut self) {
        let Grab::Drag(drag) = &self.grab else { return };
        let rests = drag.rest.1.elapsed() >= HOLD;
        let target = self.target(drag);
        let target = target.filter(|_| rests || drag.onto == target);
        if let Grab::Drag(drag) = &mut self.grab {
            self.dirty |= drag.onto != target;
            drag.onto = target;
        }
    }
    fn start_writing(&mut self, card: Option<usize>, at: (f64, f64), tool: Tool) -> Grab {
        // A page that is not there takes no ink.
        if card.is_some_and(|i| self.stack(i).is_some() && self.page(i).is_none()) {
            return Grab::None;
        }
        let doc = card.and_then(|i| Some((self.doc(i)?.1, self.page(i)?)));
        if let Some((Err(e), _)) = doc.map(|(d, p)| (d.notes.as_ref(), p)) {
            let e = e.clone();
            self.say(&e);
            return Grab::None;
        }
        let target = if tool == Tool::Pdf {
            let (x, y) = self.frame(card).world(at.0, at.1);
            let target = doc.map(|(d, page)| PdfTarget::new(d.contents.bounds[page as usize]));
            match target.filter(|t| t.contains(x, y)) {
                Some(target) => Some(target),
                None => return Grab::None,
            }
        } else {
            None
        };
        Grab::Write(Writing {
            card,
            stroke: Stroke::new(target),
            stopped: false,
        })
    }
    fn write(&mut self, x: f64, y: f64, pressure: Option<f64>) {
        let Grab::Write(w) = &self.grab else { return };
        let (x, y) = self.frame(w.card).world(x, y);
        let Grab::Write(w) = &mut self.grab else {
            return;
        };
        w.stopped |= w.stroke.pdf.as_ref().is_some_and(|p| !p.contains(x, y));
        if !w.stopped {
            // A mouse has no pressure. It writes a line of medium width.
            let p = pressure.unwrap_or(0.55).clamp(0., 1.);
            w.stroke.push(x, y, p);
        }
    }
    pub fn drag(&mut self, x: f64, y: f64, pressure: Option<f64>) {
        if let &Grab::Hold {
            card, title, at, ..
        } = &self.grab
        {
            if (x - at.0).hypot(y - at.1) < CLICK {
                return;
            }
            self.grab = if title {
                self.raise(card);
                self.drag_from(at, None)
            } else {
                self.pan_from(at)
            };
        }
        let z = self.layout.zoom;
        match &mut self.grab {
            Grab::None | Grab::Press(..) | Grab::Hold { .. } => {}
            Grab::Write(_) => self.write(x, y, pressure),
            &mut Grab::Slide(i) => self.slide(i, x, y),
            &mut Grab::Pan { at, from } => {
                self.layout.cx = from.0 - (x - at.0) / z;
                self.layout.cy = from.1 - (y - at.1) / z;
                self.touch();
            }
            Grab::Drag(drag) => {
                let card = self.layout.cards.last_mut().unwrap();
                card.x = drag.from.0 + (x - drag.at.0) / z;
                card.y = drag.from.1 + (y - drag.at.1) / z;
                if let Some(stack) = &drag.stack {
                    let (dx, dy) = (card.x - stack.x, card.y - stack.y);
                    drag.away |= dx.abs() > drag.size.0 / 2. || dy.abs() > drag.size.1 / 2.;
                }
                if (x - drag.rest.0.0).hypot(y - drag.rest.0.1) >= CLICK {
                    drag.rest = ((x, y), Instant::now());
                }
                self.touch();
                self.aim();
            }
        }
    }
    /// Ends a press. Returns the card whose PDF the user wants to export.
    pub fn release(&mut self, x: f64, y: f64) -> Option<usize> {
        match std::mem::replace(&mut self.grab, Grab::None) {
            Grab::None | Grab::Hold { .. } | Grab::Pan { .. } | Grab::Slide(_) => {}
            Grab::Write(w) => self.finish(w),
            Grab::Drag(drag) => self.drop(drag),
            Grab::Press(i, action) if self.hit(x, y) == Hit::Button(i, action) => match action {
                Action::Previous => self.step(i, -1),
                Action::Next => self.step(i, 1),
                Action::Export => return Some(i),
                Action::Close => {
                    let gone = vec![self.layout.cards.remove(i)];
                    self.record(Edit::Swap { gone, new: vec![] });
                }
            },
            Grab::Press(..) => {}
        }
        None
    }
    /// Lets the last card go where it is.
    fn drop(&mut self, drag: Drag) {
        self.dirty = true;
        let onto = drag.onto.and_then(|id| self.index(id));
        let mut gone = vec![];
        let mut new = vec![];
        if let Some(stack) = drag.stack {
            let i = self.index(stack.id).unwrap();
            if !drag.away {
                self.layout.cards.pop();
                self.layout.cards[i] = stack;
                return self.touch();
            }
            new.push(stack.id);
            gone.push(stack);
        }
        let last = self.layout.cards.last().unwrap();
        if let Some(i) = onto {
            let mut card = self.layout.cards.pop().unwrap();
            if gone.is_empty() {
                (card.x, card.y) = drag.from;
                gone.push(card.clone());
            }
            let target = &mut self.layout.cards[i];
            if gone[0].id != target.id {
                gone.push(target.clone());
                new.push(target.id);
            }
            if let (Item::Stack(target), Item::Stack(stack)) = (&mut target.item, card.item) {
                target.put(stack);
            }
        } else if gone.is_empty() {
            let (id, to) = (last.id, (last.x, last.y));
            if drag.from != to {
                self.record(Edit::Move(id, drag.from, to));
            }
            return;
        } else {
            new.push(last.id);
        }
        let new = new.into_iter().filter_map(|id| self.index(id));
        let new: Vec<_> = new.map(|i| self.layout.cards[i].clone()).collect();
        if let ([Card { item: a, .. }], [Card { item: b, .. }]) = (&gone[..], &new[..]) {
            if matches!((a, b), (Item::Stack(a), Item::Stack(b)) if a == b) {
                // The page is back where it came from.
                return self.touch();
            }
        }
        self.record(Edit::Swap { gone, new });
    }
    fn finish(&mut self, w: Writing) {
        if w.stroke.points.is_empty() {
            return;
        }
        let pdf = w
            .card
            .and_then(|i| Some((self.doc(i)?.0.clone(), self.page(i)?)));
        let card = w.card.map(|i| self.layout.cards[i].id);
        if let Some((path, page)) = pdf {
            if let Some(notes) = self.notes(&path) {
                notes.add(page, w.stroke);
                self.record(Edit::Pdf(path));
            }
        } else if let Some(ink) = self.ink(card) {
            ink.push(w.stroke.clone());
            self.record(Edit::Ink(card, w.stroke));
        }
    }
    fn notes(&mut self, path: &Path) -> Option<&mut Notebook> {
        self.docs.get_mut(path)?.notes.as_mut().ok()
    }
    /// The ink that the desk file holds, on a card or on the desk.
    fn ink(&mut self, card: Option<u64>) -> Option<&mut Vec<Stroke>> {
        let Some(id) = card else {
            return Some(&mut self.layout.ink);
        };
        let card = self.layout.cards.iter_mut().find(|c| c.id == id)?;
        match &mut card.item {
            Item::File(file) => Some(&mut file.ink),
            Item::Stack(_) => None,
        }
    }

    // --- History ---

    fn record(&mut self, edit: Edit) {
        self.redo.clear();
        self.undo.push(edit);
        self.settle();
    }
    /// Saves at once, so a crash loses no ink. A failure is tried again until it works.
    fn settle(&mut self) {
        self.show_hidden();
        self.selected = None;
        self.touch();
        self.autosave();
    }
    fn show_hidden(&mut self) {
        for doc in self.docs.values_mut() {
            if let Ok(notes) = &doc.notes {
                doc.pages.set_hidden(&notes.hidden);
            }
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        if self.busy() {
            return;
        }
        if let Some(edit) = self.undo.pop() {
            match &edit {
                Edit::Pdf(path) => {
                    if let Some(notes) = self.notes(path) {
                        notes.undo();
                    }
                }
                Edit::Ink(card, _) => {
                    self.ink(*card).map(Vec::pop);
                }
                Edit::Clear(card, strokes) => {
                    if let Some(ink) = self.ink(*card) {
                        *ink = strokes.clone();
                    }
                }
                Edit::Swap { gone, new } => self.swap(new, gone),
                Edit::Move(id, from, _) => self.place(*id, *from),
            }
            self.redo.push(edit);
            self.settle();
        }
    }
    pub fn redo(&mut self) {
        if self.busy() {
            return;
        }
        if let Some(edit) = self.redo.pop() {
            match &edit {
                Edit::Pdf(path) => {
                    if let Some(notes) = self.notes(path) {
                        notes.redo();
                    }
                }
                Edit::Ink(card, stroke) => {
                    if let Some(ink) = self.ink(*card) {
                        ink.push(stroke.clone());
                    }
                }
                Edit::Clear(card, _) => {
                    self.ink(*card).map(Vec::clear);
                }
                Edit::Swap { gone, new } => self.swap(gone, new),
                Edit::Move(id, _, to) => self.place(*id, *to),
            }
            self.undo.push(edit);
            self.settle();
        }
    }
    /// Puts cards in the place of others.
    fn swap(&mut self, gone: &[Card], new: &[Card]) {
        let has = |cards: &[Card], id| cards.iter().any(|c| c.id == id);
        let cards = &mut self.layout.cards;
        cards.retain(|c| !has(gone, c.id) || has(new, c.id));
        for card in new {
            match cards.iter_mut().find(|c| c.id == card.id) {
                Some(old) => *old = card.clone(),
                None => cards.push(card.clone()),
            }
        }
        self.turning = None;
        self.read_files();
    }
    fn place(&mut self, id: u64, (x, y): (f64, f64)) {
        if let Some(i) = self.index(id) {
            (self.layout.cards[i].x, self.layout.cards[i].y) = (x, y);
        }
    }
    /// What a right click at this point offers.
    pub fn commands(&mut self, x: f64, y: f64) -> Vec<(String, Command)> {
        let mut commands = vec![];
        let card = match self.hit(x, y) {
            Hit::Body(i) => Some(i),
            Hit::Desk => None,
            _ => return commands,
        };
        let id = card.map(|i| self.layout.cards[i].id);
        let pdf = card.and_then(|i| Some((i, self.doc(i)?, self.page(i)?)));
        if let Some((i, (path, doc), page)) = pdf {
            let Ok(notes) = &doc.notes else {
                return commands;
            };
            let frame = self.frame(card);
            let (px, py) = frame.world(x, y);
            let id = doc.pages.annotation_at(page, px, py, frame.z);
            if let Some(id) = &id {
                let hide = Command::Hide(path.clone(), id.clone());
                commands.push(("この注釈を非表示にする".into(), hide));
            }
            if notes.has_notes() {
                let clear = Command::ClearNotes(path.clone());
                commands.push(("このPDFのノートの線をすべて消す".into(), clear));
            }
            let lost = notes.lost();
            for (from, n) in lost.iter().take(8) {
                let label = format!(
                    "{}ページにあった手書き（{n} 本）をここに置く",
                    from.page + 1
                );
                let rescue = Command::Rescue(path.clone(), from.clone(), page);
                commands.push((label, rescue));
            }
            if !lost.is_empty() {
                let discard = Command::DiscardLost(path.clone());
                commands.push(("ページを特定できない手書きをすべて消す".into(), discard));
            }
            for offer in &notes.offers {
                let answer = |yes| Command::Answer(path.clone(), offer.path.clone(), yes);
                let from = &offer.path;
                commands.push((
                    format!("「{from}」の手書きをこの PDF に取り込む"),
                    answer(true),
                ));
                commands.push((
                    format!("「{from}」の手書きは別の PDF のもの"),
                    answer(false),
                ));
            }
            self.selected = id.map(|id| (i, id));
        } else if self.ink(id).is_some_and(|ink| !ink.is_empty()) {
            let label = match card {
                Some(_) => "この資料の手書きをすべて消す",
                None => "机の手書きをすべて消す",
            };
            commands.push((label.into(), Command::ClearInk(id)));
        }
        commands
    }
    pub fn run(&mut self, command: Command) {
        match command {
            Command::Hide(path, id) => {
                if let Some(notes) = self.notes(&path) {
                    notes.hide(id);
                    self.record(Edit::Pdf(path));
                }
            }
            Command::ClearNotes(path) => {
                if let Some(notes) = self.notes(&path) {
                    notes.clear();
                    self.record(Edit::Pdf(path));
                }
            }
            Command::Rescue(path, from, page) => {
                let doc = self.docs.get(&path);
                let bounds = doc.and_then(|d| d.contents.bounds.get(page as usize).copied());
                if let (Some(bounds), Some(notes)) = (bounds, self.notes(&path)) {
                    notes.rescue(&from, page, bounds);
                    self.record(Edit::Pdf(path));
                }
            }
            Command::DiscardLost(path) => {
                if let Some(notes) = self.notes(&path) {
                    notes.discard_lost();
                    self.record(Edit::Pdf(path));
                }
            }
            Command::Answer(path, from, accept) => {
                if let Some(notes) = self.notes(&path) {
                    notes.answer(&from, accept);
                    match accept {
                        true => self.record(Edit::Pdf(path)),
                        false => self.settle(),
                    }
                }
            }
            Command::ClearInk(card) => {
                if let Some(strokes) = self.ink(card).map(std::mem::take) {
                    self.record(Edit::Clear(card, strokes));
                }
            }
        }
    }
    /// The PDF of the front page with the strokes to write into a copy of it.
    pub fn export(&self, i: usize) -> Option<(export::Source, Vec<(i32, Stroke)>)> {
        let (_, doc) = self.doc(i)?;
        let strokes = doc.notes.as_ref().ok()?.strokes();
        let strokes = strokes.filter(|(_, s)| s.pdf.is_some());
        let strokes = strokes.map(|(page, s)| (page, s.clone())).collect();
        Some((doc.source.clone(), strokes))
    }

    // --- Drawing ---

    /// Moves the camera and takes new tiles. Returns true if the desk must be drawn again.
    pub fn tick(&mut self) -> bool {
        if let Some(a) = self.anim {
            let (v, done) = a.sample(self.size.0, self.size.1);
            self.set_view(v);
            if done {
                self.anim = None;
            }
        }
        self.rest();
        if let Some(turning) = &self.turning {
            self.dirty = true;
            if turning.started.elapsed().as_secs_f64() >= TURN {
                self.turning = None;
            }
        }
        let mut changed = self.dirty;
        for doc in self.docs.values_mut() {
            changed |= doc.pages.poll();
        }
        changed && self.size.0 > 0.
    }
    fn label(&self, text: &str, px: f64, width: f64) -> pango::Layout {
        let layout = pango::Layout::new(&self.context);
        let mut font = pango::FontDescription::from_string("Sans");
        font.set_absolute_size(px * pango::SCALE as f64);
        layout.set_font_description(Some(&font));
        layout.set_ellipsize(pango::EllipsizeMode::Middle);
        layout.set_single_paragraph_mode(true);
        layout.set_width((width.max(1.) * pango::SCALE as f64) as i32);
        layout.set_text(text);
        layout
    }
    pub fn draw(&mut self, snap: &gtk::Snapshot, scale: i32) {
        let window = Rect::new(0., 0., self.size.0, self.size.1);
        let v = self.view();
        snap.append_color(&DESK, &window.into());
        for doc in self.docs.values_mut() {
            doc.pages.begin();
        }
        let shown: Vec<_> = (0..self.layout.cards.len())
            .filter(|&i| {
                let around = v.screen(self.extent(i)).grow(2. * STRIP);
                around.overlap(window).is_some()
            })
            .collect();
        let (onto, moving) = match &self.grab {
            Grab::Drag(drag) => (drag.onto, self.layout.cards.len().checked_sub(1)),
            _ => (None, None),
        };
        // The sheets lie below every front page, so a wide stack never covers its neighbour.
        for &i in &shown {
            if moving != Some(i) {
                self.draw_sheets(snap, i, true, scale);
            }
        }
        for &i in &shown {
            if moving == Some(i) {
                // The card is in the hand, a little above the desk.
                snap.save();
                snap.translate(&graphene::Point::new(-7., -9.));
                snap.push_opacity(if onto.is_some() { 0.8 } else { 1. });
                self.draw_sheets(snap, i, true, scale);
                self.draw_card(snap, i, scale);
                snap.pop();
                snap.restore();
            } else {
                self.draw_card(snap, i, scale);
            }
        }
        draw_ink(snap, self.layout.ink.iter(), v, window);
        if let Some(i) = onto.and_then(|id| self.index(id)) {
            let area = v.screen(self.rect(i)).grow(7.);
            let outline = gsk::RoundedRect::from_rect(area.into(), 6.);
            snap.append_border(&outline, &[5.; 4], &[ACCENT; 4]);
            let hint = self.label("離すと1つのスタックになります", 15., 400.);
            let (w, _) = hint.pixel_size();
            let x = area.x + (area.w - w as f64) / 2.;
            self.draw_pill(snap, &hint, x, area.bottom() - 40.);
        }
        for doc in self.docs.values_mut() {
            doc.pages.end(self.dirty);
        }
        self.dirty = false;
    }
    /// Draws the front of a card: its page, its title strip and its slider.
    fn draw_card(&mut self, snap: &gtk::Snapshot, i: usize, scale: i32) {
        let window = Rect::new(0., 0., self.size.0, self.size.1);
        self.draw_sheets(snap, i, false, scale);
        if let Some(file) = self.file(i) {
            let area = self.view().screen(self.rect(i));
            sheet_of_paper(snap, area);
            match &file.kind {
                Kind::Image(image) => {
                    let filter = gsk::ScalingFilter::Trilinear;
                    snap.append_scaled_texture(image, filter, &area.into());
                }
                Kind::Text(layout) => {
                    snap.push_clip(&area.into());
                    let f = self.frame(Some(i));
                    snap.save();
                    snap.translate(&graphene::Point::new(f.x as f32, f.y as f32));
                    snap.scale(f.z as f32, f.z as f32);
                    snap.translate(&graphene::Point::new(35., 35.));
                    snap.append_layout(layout, &DARK);
                    snap.restore();
                    snap.pop();
                }
                Kind::Missing(error) => self.draw_error(snap, error, area),
            }
            if !file.ink.is_empty() {
                if let Some(clip) = area.overlap(window) {
                    draw_ink(snap, file.ink.iter(), self.frame(Some(i)), clip);
                }
            }
        }
        self.draw_strip(snap, i);
        self.draw_slider(snap, i);
    }
    /// Draws the pages of a stack, either the ones behind its front or the front.
    fn draw_sheets(&mut self, snap: &gtk::Snapshot, i: usize, behind: bool, scale: i32) {
        let (c, v, n) = (&self.layout.cards[i], self.view(), self.sheets(i) as f64);
        let (left, top) = (c.x, c.y);
        let window = Rect::new(0., 0., self.size.0, self.size.1);
        for (place, depth) in self.layers(i) {
            if (depth >= 1.) != behind {
                continue;
            }
            // The sheet that leaves in front goes further, or the next one would hide its way.
            let step = if depth < 0. { 4. * depth } else { depth };
            let (x, y) = (left + step * SHEET.0, top + step * SHEET.1);
            let sheet = self.stack(i).unwrap().sheets()[place].clone();
            let (w, h) = page_size(self.bounds_of(&sheet));
            let area = v.screen(Rect::new(x, y, w, h));
            if area.grow(20.).overlap(window).is_none() {
                continue;
            }
            let alpha = (1. + depth).min(n + 1. - depth).min(1.);
            snap.push_opacity(alpha);
            sheet_of_paper(snap, area);
            let page = self.page_of(&sheet);
            let path = self.pdf(&sheet.source).map(|(path, _)| path.clone());
            match (path, page) {
                (Some(path), Some(page)) => {
                    let depth = depth.max(0.).round() as i32;
                    self.draw_page(snap, &path, page as i32, area, depth, scale);
                }
                _ if behind => {}
                (Some(_), None) => self.draw_error(snap, "このページはPDFからなくなりました", area),
                (None, _) => {
                    let error = self.links.get(&sheet.source).and_then(|l| l.error);
                    self.draw_error(snap, error.unwrap_or(GONE), area);
                }
            }
            if depth > 0. {
                let shade = gdk::RGBA::new(0., 0., 0., 0.035 * depth as f32);
                snap.append_color(&shade, &area.into());
            }
            snap.pop();
        }
    }
    fn draw_error(&self, snap: &gtk::Snapshot, error: &str, area: Rect) {
        let layout = self.label(error, 13., area.w - 24.);
        text(snap, &layout, area.x + 12., area.y + 12., &DARK);
    }
    /// Draws a short note, inside the window.
    fn draw_pill(&self, snap: &gtk::Snapshot, label: &pango::Layout, x: f64, y: f64) {
        let (w, h) = label.pixel_size();
        let (w, h) = (w as f64, h as f64);
        let x = x.min(self.size.0 - w - 14.).max(14.);
        let y = y.min(self.size.1 - 34.).max(6.);
        let area = Rect::new(x - 10., y, w + 20., 28.);
        let pill = gsk::RoundedRect::from_rect(area.into(), 9.);
        snap.push_rounded_clip(&pill);
        snap.append_color(&gdk::RGBA::new(0.08, 0.09, 0.11, 0.9), pill.bounds());
        snap.pop();
        text(snap, label, x, y + (28. - h) / 2., &TEXT);
    }
    /// `depth` counts the sheets in front of the page. A page that will soon be in front is
    /// ready before it gets there. Of the others, usually only the edges are in sight.
    fn draw_page(
        &mut self,
        snap: &gtk::Snapshot,
        path: &Path,
        page: i32,
        area: Rect,
        depth: i32,
        scale: i32,
    ) {
        let window = Rect::new(0., 0., self.size.0, self.size.1);
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        let frame = page_frame(area, doc.contents.bounds[page as usize]);
        doc.pages
            .draw(snap, page, frame, area, self.size, depth, scale);
        if depth > 1 {
            return;
        }
        if let Ok(notes) = &doc.notes {
            let ink = notes.strokes().filter(|(p, _)| *p == page);
            draw_ink(snap, ink.map(|(_, s)| s), frame, window);
        }
        if doc.pages.failed(page) {
            let error = self.label("このページを表示できません", 13., area.w - 24.);
            let red = gdk::RGBA::new(0.7, 0.2, 0.1, 1.);
            text(snap, &error, area.x + 12., area.y + 12., &red);
        }
    }
    fn draw_strip(&self, snap: &gtk::Snapshot, i: usize) {
        let (strip, buttons) = self.strip(i);
        // The strip can lie on another card, or on its own page when the card is scrolled away.
        snap.append_color(&DESK, &strip.into());
        if strip.w < 60. {
            return;
        }
        let left = buttons.last().map_or(strip.right(), |(_, r)| r.x);
        let count = self.count(i).map(|t| self.label(&t, 12., 90.));
        let count_w = count.as_ref().map_or(0., |l| l.pixel_size().0 as f64 + 10.);
        let room = left - strip.x - 12.;
        let mut end = left - 6.;
        if let Some(count) = count.filter(|_| room > count_w) {
            end -= count_w;
            let y = strip.y + (STRIP - count.pixel_size().1 as f64) / 2.;
            text(snap, &count, end + 4., y, &TEXT);
        }
        if end - strip.x > 40. {
            let title = self.label(&self.title(i), 13., end - strip.x - 10.);
            let y = strip.y + (STRIP - title.pixel_size().1 as f64) / 2.;
            text(snap, &title, strip.x + 6., y, &TEXT);
        }
        if let Some(clip) = strip.overlap(Rect::new(0., 0., self.size.0, self.size.1)) {
            let cr = snap.append_cairo(&clip.into());
            for (action, r) in buttons {
                let (icon, on) = match action {
                    Action::Previous => (IconKind::Previous, self.neighbour(i, -1).is_some()),
                    Action::Next => (IconKind::Next, self.neighbour(i, 1).is_some()),
                    Action::Export => (IconKind::Export, true),
                    Action::Close => (IconKind::Close, true),
                };
                draw_icon(&cr, icon, r.grow(-7.), if on { TEXT } else { FAINT });
            }
        }
    }
    /// The number of the front page in its PDF.
    fn count(&self, i: usize) -> Option<String> {
        let pages = self.doc(i)?.1.pages.pdf.pages;
        Some(format!("{} / {pages}", self.page(i)? + 1))
    }
    fn draw_slider(&self, snap: &gtk::Snapshot, i: usize) {
        let Some([a, b]) = self.slider(i) else { return };
        let area = Rect::new(a.0, a.1, b.0 - a.0, b.1 - a.1).grow(REACH);
        let Some(area) = area.overlap(Rect::new(0., 0., self.size.0, self.size.1)) else {
            return;
        };
        let Some(stack) = self.stack(i) else { return };
        let t = stack.top() as f64 / (stack.sheets().len() - 1) as f64;
        let c = snap.append_cairo(&area.into());
        let full = std::f64::consts::TAU;
        c.set_source_rgba(0.96, 0.965, 0.98, 0.75);
        c.set_line_width(2.);
        c.move_to(a.0, a.1);
        c.line_to(b.0, b.1);
        let _ = c.stroke();
        for (x, y) in [a, b] {
            c.arc(x, y, 3.5, 0., full);
            let _ = c.fill();
        }
        let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        c.arc(x, y, 8., 0., full);
        c.set_source_color(&ACCENT);
        let _ = c.fill();
        drop(c);
        let count = self
            .count(i)
            .filter(|_| self.slider == Some(self.layout.cards[i].id));
        if let Some(count) = count {
            let label = self.label(&count, 15., 200.);
            let (w, _) = label.pixel_size();
            self.draw_pill(snap, &label, x - w as f64 - 28., y + 6.);
        }
    }
    fn title(&self, i: usize) -> String {
        let (source, stamp) = match &self.layout.cards[i].item {
            Item::Stack(stack) => {
                let source = &*stack.front().source;
                let link = self.links.get(source).filter(|l| l.error.is_none());
                (source, link.and_then(|l| l.stamp.as_ref()))
            }
            Item::File(file) => {
                let missing = matches!(file.kind, Kind::Missing(_));
                (&file.source, file.stamp.as_ref().filter(|_| !missing))
            }
        };
        match stamp {
            None => source.relative.to_string_lossy().into_owned(),
            Some(stamp) if source.relative.as_os_str().is_empty() => {
                let folder = stamp.path.parent().and_then(|p| p.file_name());
                folder.unwrap_or_default().to_string_lossy().into_owned()
            }
            Some(stamp) => title(&stamp.path),
        }
    }
    /// Draws what changes while the desk below it stays the same.
    pub fn draw_overlay(&self, c: &gtk::cairo::Context) {
        if let Some((i, id)) = &self.selected {
            if let Some((_, doc)) = self.doc(*i) {
                if let Some(r) = doc.pages.annotation(id) {
                    let r = self.frame(Some(*i)).screen(r).grow(3.);
                    c.rectangle(r.x, r.y, r.w, r.h);
                    c.set_source_rgba(0.16, 0.52, 0.95, 0.14);
                    let _ = c.fill_preserve();
                    c.set_source_rgb(0.16, 0.52, 0.95);
                    c.set_line_width(1.5);
                    let _ = c.stroke();
                }
            }
        }
        if let Grab::Write(w) = &self.grab {
            let v = self.frame(w.card);
            c.translate(v.x, v.y);
            c.scale(v.z, v.z);
            w.stroke.draw(c, v.z);
        }
    }
}

pub fn title(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    name.into_owned()
}
/// Maps the canvas of a PDF page to the screen, so that the page itself covers `area`.
fn page_frame(area: Rect, bounds: [f32; 4]) -> View {
    let (page, _) = on_canvas(bounds);
    let z = area.w / page.w;
    View {
        x: area.x - page.x * z,
        y: area.y - page.y * z,
        z,
    }
}
/// How far the nearest point of the line from `a` to `b` is along it, from 0 to 1.
fn along(a: (f64, f64), b: (f64, f64), x: f64, y: f64) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0., 1.)
}
fn text(snap: &gtk::Snapshot, layout: &pango::Layout, x: f64, y: f64, color: &gdk::RGBA) {
    snap.save();
    snap.translate(&graphene::Point::new(x as f32, y as f32));
    snap.append_layout(layout, color);
    snap.restore();
}
fn sheet_of_paper(snap: &gtk::Snapshot, area: Rect) {
    let outline = gsk::RoundedRect::from_rect(area.into(), 0.);
    let blur = (area.w as f32 * 0.03).min(14.);
    let shadow = gdk::RGBA::new(0., 0., 0., 0.38);
    snap.append_outset_shadow(&outline, &shadow, 0., blur * 0.3, 0., blur);
    snap.append_color(&gdk::RGBA::new(0.975, 0.975, 0.965, 1.), &area.into());
    let edge = gdk::RGBA::new(0., 0., 0., 0.22);
    snap.append_border(&outline, &[1.; 4], &[edge; 4]);
}
fn draw_ink<'a>(snap: &gtk::Snapshot, ink: impl Iterator<Item = &'a Stroke>, v: View, clip: Rect) {
    let seen: Vec<_> = ink
        .filter_map(|s| Some((s, v.screen(s.bounds()).overlap(clip)?)))
        .collect();
    let Some(area) = seen.iter().map(|(_, r)| *r).reduce(Rect::union) else {
        return;
    };
    let c = snap.append_cairo(&area.into());
    c.translate(v.x, v.y);
    c.scale(v.z, v.z);
    for (stroke, _) in seen {
        stroke.draw(&c, v.z);
    }
}

#[cfg(test)]
#[path = "ink_tests.rs"]
mod ink_tests;
#[cfg(test)]
mod tests {
    use super::*;

    /// A PDF whose pages all look different.
    fn pdf(pages: usize) -> Vec<u8> {
        book(&(0..pages).map(|i| i.to_string()).collect::<Vec<_>>())
    }
    /// A PDF with its name and a line on each page. A page without a name is blank.
    pub fn book(names: &[impl AsRef<str>]) -> Vec<u8> {
        book_with(names, "", (612, 792))
    }
    /// `catalog` goes into the root object of the file. Every page has this size.
    pub fn book_with(
        names: &[impl AsRef<str>],
        catalog: &str,
        (width, height): (i32, i32),
    ) -> Vec<u8> {
        let pages = names.len();
        let kids: String = (0..pages).map(|i| format!("{} 0 R ", i + 3)).collect();
        let mut objects = vec![
            format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
            format!("<</Type/Pages/Count {pages}/Kids[{kids}]>>"),
        ];
        objects.extend((0..pages).map(|i| {
            let (content, font) = (pages + 3 + i, 2 * pages + 3);
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {width} {height}]/Resources<</Font<</F {font} 0 R>>>>/Contents {content} 0 R>>")
        }));
        objects.extend(names.iter().map(|name| {
            let place = name
                .as_ref()
                .bytes()
                .fold(0, |n, b| n * 7 % 600 + b as usize);
            let line = format!(
                "9 9 m {place} 700 l S BT /F 12 Tf 72 720 Td ({}) Tj ET",
                name.as_ref()
            );
            let line = if name.as_ref().is_empty() { "" } else { &line };
            format!("<</Length {}>>stream\n{line}\nendstream", line.len())
        }));
        objects.push("<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into());

        let mut out = "%PDF-1.4\n".to_string();
        let mut xref = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for (i, object) in objects.iter().enumerate() {
            xref += &format!("{:010} 00000 n \n", out.len());
            out += &format!("{} 0 obj\n{object}\nendobj\n", i + 1);
        }
        let start = out.len();
        let size = objects.len() + 1;
        out += &format!("{xref}trailer<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
        out.into_bytes()
    }
    /// A Vault with a book of 100 pages, an image and the desk `Desks/机`.
    pub struct Vault {
        _tmp: tempfile::TempDir,
        pub root: PathBuf,
    }
    impl Vault {
        pub fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            for dir in ["Library", "Desks/机"] {
                fs::create_dir_all(root.join(dir)).unwrap();
            }
            fs::write(root.join("Library/本.pdf"), pdf(100)).unwrap();
            let pixels = glib::Bytes::from_static(&[255; 6]);
            gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8, &pixels, 6)
                .save_to_png(root.join("Desks/机/図.png"))
                .unwrap();
            Self { _tmp: tmp, root }
        }
        pub fn open(&self, desk: &str) -> Desk {
            let opened = Opened::read(&self.root, &self.root.join(desk)).unwrap();
            let mut d = Desk::new(opened, self.root.join("data"), pango::Context::new());
            d.resize(1360., 910.);
            d
        }
        /// The desk with these files on it, each in its own place.
        pub fn with(&self, files: &[&str]) -> Desk {
            let mut d = self.open("Desks/机");
            for file in files {
                d.add(self.root.join(file));
            }
            d.set_view(d.fit_view());
            d.anim = None;
            assert_eq!(d.message, "");
            d
        }
        /// Writes a PDF of two pages with this size into the Library.
        fn sized(&self, name: &str, size: (i32, i32)) -> PathBuf {
            let path = self.root.join("Library").join(name);
            fs::write(&path, book_with(&[name, "last"], "", size)).unwrap();
            path
        }
        pub fn saved(&self) -> serde_json::Value {
            let file = self.root.join("Desks/机/.bookmap.json");
            serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
        }
    }
    impl Desk {
        pub fn stroke(&mut self, tool: Tool, points: &[(f64, f64)]) {
            let (x, y) = points[0];
            self.press(x, y, tool, Some(0.25));
            for &(x, y) in &points[1..] {
                self.drag(x, y, Some(1.));
            }
            let &(x, y) = points.last().unwrap();
            self.release(x, y);
        }
        pub fn at(&self, card: usize, x: f64, y: f64) -> (f64, f64) {
            let r = self.view().screen(self.rect(card));
            (r.x + r.w * x, r.y + r.h * y)
        }
        pub fn click(&mut self, card: usize, action: Action) -> Option<usize> {
            let buttons = self.strip(card).1;
            let r = buttons.iter().find(|(a, _)| *a == action).unwrap().1;
            let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
            self.press(x, y, Tool::Hand, None);
            self.release(x, y)
        }
        fn page_ink(&self, card: usize) -> usize {
            let (_, doc) = self.doc(card).unwrap();
            let ink = doc.notes.as_ref().unwrap().strokes();
            ink.filter(|(p, _)| Some(*p) == self.page(card)).count()
        }
        /// Turns a stack to one of its pages.
        pub fn open_page(&mut self, card: usize, page: i32) {
            let sheets = self.stack(card).unwrap().sheets();
            let place = sheets.iter().position(|s| s.page.page as i32 == page);
            self.turn_to(card, place.unwrap(), 1);
        }
        /// The stacks with the pages in them. `*` is the front page.
        pub fn stacks_now(&self) -> String {
            let stack = |(_, stack): (usize, &Stack)| {
                let sheet = |(i, s): (usize, &Sheet)| {
                    let name = title(&s.source.relative);
                    let front = if i == stack.top() { "*" } else { "" };
                    let page = self.page_of(s).map_or("?".into(), |p| p.to_string());
                    format!("{name}{page}{front}")
                };
                let sheets = stack.sheets().iter().enumerate().map(sheet);
                sheets.collect::<Vec<_>>().join(" ")
            };
            self.stacks().map(stack).collect::<Vec<_>>().join(" | ")
        }
        /// Lets the camera come to its place.
        fn arrive(&mut self) {
            let anim = self.anim.take().unwrap();
            self.set_view(anim.target);
        }
        /// Lets the pointer rest long enough.
        fn wait(&mut self) {
            let past = Instant::now() - HOLD;
            match &mut self.grab {
                Grab::Hold { since, .. } => *since = past,
                Grab::Drag(drag) => drag.rest.1 = past,
                _ => {}
            }
            self.tick();
        }
        fn grip(&self, card: usize) -> (f64, f64) {
            let strip = self.strip(card).0;
            (strip.x + 9., strip.y + 9.)
        }
        /// Moves the front page of a stack by so many widths and heights of a page.
        fn take_page(&mut self, card: usize, x: f64, y: f64) {
            let (from, to) = (self.at(card, 0.3, 0.3), self.at(card, 0.3 + x, 0.3 + y));
            self.press(from.0, from.1, Tool::Hand, None);
            self.wait();
            self.drag(to.0, to.1, None);
            self.release(to.0, to.1);
        }
        /// Drags a card by its title onto another one and lets it rest there.
        fn join(&mut self, card: usize, onto: usize) {
            let (from, to) = (self.grip(card), self.grip(onto));
            self.press(from.0, from.1, Tool::Hand, None);
            self.drag(to.0, to.1, None);
            self.wait();
            self.release(to.0, to.1);
        }
        /// Waits until the renderer has read the annotations of a page, as the first frame does.
        pub fn read_page(&mut self, card: usize) {
            let path = self.doc(card).unwrap().0.clone();
            let page = self.page(card).unwrap();
            let doc = self.docs.get_mut(&path).unwrap();
            let tile = crate::pdf::Tile {
                page,
                revision: 0,
                level: -3,
                x: 0,
                y: 0,
            };
            let hidden = Default::default();
            let tiles = vec![tile];
            doc.pages
                .pdf
                .jobs
                .send(crate::pdf::Batch { tiles, hidden })
                .unwrap();
            for _ in 0..500 {
                doc.pages.poll();
                if doc.pages.pdf.annotations.contains_key(&page) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the page was not read");
        }
    }

    /// A desk with two short PDFs, `a` with 4 pages and `b` with 2.
    fn short() -> (Vault, Desk) {
        let v = Vault::new();
        fs::write(v.root.join("Library/a.pdf"), book(&["0", "1", "2", "3"])).unwrap();
        fs::write(v.root.join("Library/b.pdf"), book(&["x", "y"])).unwrap();
        let mut d = v.with(&["Library/a.pdf", "Library/b.pdf"]);
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        d.zoom_step(0.5);
        d.arrive();
        (v, d)
    }
    #[test]
    fn a_page_comes_off_its_stack_and_goes_back() {
        let (v, mut d) = short();
        let steps = d.undo.len();
        d.take_page(0, 0., 1.5);
        assert_eq!(d.stacks_now(), "a1* a2 a3 | b0* b1 | a0*");
        assert_eq!((d.sheets(0), d.sheets(2)), (2, 0));
        let (a, b) = (d.rect(0), d.rect(2));
        assert!((b.x - a.x).abs() < 0.01 && (b.y - a.y - 1.5 * a.h).abs() < 0.01);
        assert_eq!(v.open("Desks/机").stacks_now(), d.stacks_now());

        // The page is dropped on the stack, first in passing and then after a rest.
        let (from, to) = (d.grip(2), d.grip(0));
        d.stroke(Tool::Hand, &[from, to]);
        assert_eq!(d.stacks_now(), "a1* a2 a3 | b0* b1 | a0*");
        d.undo();
        d.join(2, 0);
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        d.undo();
        assert_eq!(d.stacks_now(), "a1* a2 a3 | b0* b1 | a0*");
        d.undo();
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        assert_eq!(d.undo.len(), steps);
        d.redo();
        d.redo();
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
    }
    #[test]
    fn a_saved_desk_opens_as_it_was() {
        let v = Vault::new();
        fs::write(v.root.join("Desks/机/文.txt"), "a").unwrap();
        let mut d = v.with(&["Library/本.pdf", "Desks/机/図.png", "Desks/机/文.txt"]);
        // The stroke of a pen that tells a page from others that look the same.
        let sheet = |sheet: &Sheet| {
            let mut sheet = sheet.clone();
            if [3, 5].contains(&sheet.page.page) {
                sheet.page.near = vec![sheet.page.page.to_string()];
            }
            sheet
        };
        let sheets = d.stack(0).unwrap().sheets().iter().map(sheet).collect();
        *d.stack_mut(0).unwrap() = Stack::new(sheets, 4).unwrap();
        d.touch();
        d.save().unwrap();
        let saved = fs::read(v.root.join("Desks/机/.bookmap.json")).unwrap();
        let saved: Layout = serde_json::from_slice(&saved).unwrap();
        assert!(matches!(&saved.cards[0].item, Item::Stack(s) if s == d.stack(0).unwrap()));

        let again = v.open("Desks/机");
        assert_eq!(again.stacks_now(), d.stacks_now());
        assert!(matches!(again.file(1).unwrap().kind, Kind::Image(_)));
        assert!(matches!(again.file(2).unwrap().kind, Kind::Text(_)));
    }
    #[test]
    fn a_page_that_did_not_leave_its_stack_stays_there() {
        let (_v, mut d) = short();
        let steps = d.undo.len();
        for (x, y) in [(0., 0.), (0.3, 0.3)] {
            d.take_page(0, x, y);
            assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        }
        // Resting above the own stack does not join both again, but coming back does.
        let from = d.at(0, 0.3, 0.3);
        d.press(from.0, from.1, Tool::Hand, None);
        d.wait();
        d.wait();
        assert!(matches!(&d.grab, Grab::Drag(drag) if drag.onto.is_none()));
        let away = d.at(0, 0.3, 1.8);
        d.drag(away.0, away.1, None);
        d.drag(from.0, from.1, None);
        d.wait();
        assert!(matches!(&d.grab, Grab::Drag(drag) if drag.onto.is_some()));
        d.release(from.0, from.1);
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        assert_eq!(d.undo.len(), steps);
    }
    #[test]
    fn a_drag_without_a_rest_moves_the_stack_or_the_desk() {
        let (_v, mut d) = short();
        let place = |d: &Desk, id| {
            let c = &d.layout.cards[d.index(id).unwrap()];
            (c.x, c.y)
        };
        let id = d.layout.cards[0].id;
        let (from, center) = (place(&d, id), d.layout.cx);
        let body = d.at(0, 0.5, 0.5);
        d.stroke(Tool::Hand, &[body, (body.0 - 50., body.1)]);
        assert_eq!(place(&d, id), from);
        assert!(d.layout.cx > center);
        let grip = d.grip(0);
        d.stroke(Tool::Hand, &[grip, (grip.0, grip.1 + 300.)]);
        assert_eq!(d.stacks_now(), "b0* b1 | a0* a1 a2 a3", "it is on top now");
        assert!(place(&d, id).1 > from.1);

        // The title takes a page off with any tool. On the page itself, a pen writes.
        let body = d.at(1, 0.5, 0.5);
        d.press(body.0, body.1, Tool::Note, None);
        d.wait();
        assert!(d.writing());
        d.release(body.0, body.1);
        let grip = d.grip(1);
        d.press(grip.0, grip.1, Tool::Note, None);
        d.wait();
        d.drag(grip.0 + 400., grip.1, None);
        d.release(grip.0 + 400., grip.1);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* a2 a3 | a0*");
        // The only page of a stack moves as the stack that it is.
        let steps = d.undo.len();
        d.take_page(2, 0.2, 0.);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* a2 a3 | a0*");
        assert_eq!(d.undo.len(), steps + 1);
    }
    #[test]
    fn stacks_of_two_pdfs_become_one() {
        let (v, mut d) = short();
        d.open_page(0, 2);
        d.join(1, 0);
        assert_eq!(d.stacks_now(), "a0 a1 b0* b1 a2 a3");
        assert_eq!(
            (d.title(0), d.count(0).unwrap()),
            ("b".into(), "1 / 2".into())
        );
        let line = [d.at(0, 0.2, 0.2), d.at(0, 0.4, 0.3)];
        d.stroke(Tool::Note, &line);
        drop(d);
        let mut d = v.open("Desks/机");
        assert_eq!(d.stacks_now(), "a0 a1 b0* b1 a2 a3");
        assert_eq!(d.page_ink(0), 1);
        // The buttons follow the PDF of the front page and stay in the stack.
        d.click(0, Action::Next);
        assert_eq!(d.stacks_now(), "a0 a1 b0 b1* a2 a3");
        d.click(0, Action::Next);
        assert_eq!(d.stacks_now(), "a0 a1 b0 b1* a2 a3");
    }
    #[test]
    fn a_page_is_as_large_as_its_pdf_says() {
        let v = Vault::new();
        // 612 units of a PDF are 600 on the desk.
        let pdfs = [
            ("letter.pdf", (612, 792), (600., 776.47)),
            ("landscape.pdf", (1224, 306), (1200., 300.)),
            ("small.pdf", (153, 306), (150., 300.)),
        ];
        let mut d = v.with(&[]);
        for (name, size, _) in pdfs {
            d.add(v.sized(name, size));
            d.arrive();
        }
        for (i, (name, _, (w, h))) in pdfs.into_iter().enumerate() {
            let card = &d.layout.cards[i];
            for (outside, hit) in [(-2., Hit::Body(i)), (2., Hit::Desk)] {
                for (x, y) in [(w + outside, h - 2.), (w - 2., h + outside)] {
                    let corner = d.view().screen(Rect::new(card.x + x, card.y + y, 0., 0.));
                    assert_eq!(d.hit(corner.x, corner.y), hit, "{name}");
                }
            }
        }
    }
    #[test]
    fn a_line_near_the_edge_keeps_its_place_in_the_exported_file() {
        for (w, h) in [(842., 595.), (200., 400.)] {
            let v = Vault::new();
            let pdf = v.sized("a.pdf", (w as i32, h as i32));
            let mut d = v.with(&["Library/a.pdf"]);
            // A point of the page, in PDF units from its upper left corner.
            let (card, view) = (d.rect(0), d.view());
            let at = |x: f64, y: f64| {
                let (x, y) = (card.x + x * 600. / 612., card.y + y * 600. / 612.);
                (view.x + x * view.z, view.y + y * view.z)
            };
            for outside in [at(w + 3., 50.), at(50., h + 3.)] {
                d.stroke(Tool::Pdf, &[outside, at(50., 50.)]);
            }
            assert!(d.export(0).unwrap().1.is_empty());
            d.stroke(Tool::Pdf, &[at(w - 4., 100.), at(w - 4., 300.)]);
            let copy = v.root.join("Library/copy.pdf");
            crate::pdf::export(&pdf, &copy, &d.export(0).unwrap().1, None).unwrap();

            let file = fs::read(&copy).unwrap();
            let file = String::from_utf8_lossy(&file);
            let ink = file.split_once("/InkList[[").unwrap().1;
            let ink = ink.split_once(']').unwrap().0.split_whitespace();
            let ink: Vec<f64> = ink.map(|n| n.parse().unwrap()).collect();
            // A PDF counts from its lower left corner.
            let expected = [w - 4., h - 100., w - 4., h - 300.];
            let near = ink.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.05);
            assert!(ink.len() == 4 && near, "{ink:?} {expected:?}");
        }
    }
    #[test]
    fn pages_of_two_sizes_lie_in_one_stack() {
        let v = Vault::new();
        v.sized("s.pdf", (153, 204));
        v.sized("l.pdf", (1224, 1530));
        let mut d = v.with(&["Library/s.pdf", "Library/l.pdf"]);
        d.join(1, 0);
        assert_eq!(d.stacks_now(), "l0* l1 s0 s1");
        // The pointer stays where it is.
        let [(x, y), _] = d.slider(0).unwrap();
        for now in ["l0 l1* s0 s1", "l0 l1 s0* s1", "l0 l1 s0 s1*"] {
            d.wheel(x, y, 1., false);
            assert_eq!(d.stacks_now(), now);
        }
        assert!(d.bounds().unwrap().w > 1200., "the large pages are behind");
        // It moves by more than half of itself, but by less than half of a large page.
        d.take_page(0, 0.6, 0.);
        assert_eq!(d.stacks_now(), "l0* l1 s0 | s1*");
    }
    #[test]
    fn files_that_are_dropped_together_lie_side_by_side() {
        let v = Vault::new();
        let files = [("a.pdf", (153, 306)), ("b.pdf", (1224, 306))];
        let files = files.map(|(name, size)| v.sized(name, size));
        let mut d = v.with(&[]);
        let (x, y) = d.view().world(400., 300.);
        d.add_at(files.into_iter(), 400., 300.);
        let (a, b) = (d.extent(0), d.rect(1));
        assert!((a.x + 75. - x).abs() < 0.01 && (a.y - y).abs() < 0.01);
        assert!(a.right() < b.x && a.y == b.y);
    }
    #[test]
    fn leaving_a_stack_calls_the_union_off() {
        let (_v, mut d) = short();
        let (from, to) = (d.grip(1), d.grip(0));
        d.press(from.0, from.1, Tool::Hand, None);
        d.drag(to.0, to.1, None);
        d.wait();
        assert!(matches!(&d.grab, Grab::Drag(drag) if drag.onto.is_some()));
        d.drag(to.0 + 5., to.1, None);
        assert!(matches!(&d.grab, Grab::Drag(drag) if drag.onto.is_some()));
        d.drag(to.0 - 400., to.1, None);
        d.drag(to.0, to.1, None);
        d.release(to.0, to.1);
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
        d.undo();
        assert_eq!(d.stacks_now(), "a0* a1 a2 a3 | b0* b1");
    }
    #[test]
    fn the_wheel_turns_a_stack_on_its_slider() {
        let (v, mut d) = short();
        let [a, _] = d.slider(0).unwrap();
        let zoom = d.zoom();
        for (dy, front) in [(1., 1), (0.5, 1), (0.5, 2), (2., 0), (-1., 3)] {
            d.wheel(a.0, a.1, dy, false);
            assert_eq!(d.page(0), Some(front));
        }
        assert_eq!(d.zoom(), zoom);
        let body = d.at(0, 0.5, 0.5);
        d.wheel(body.0, body.1, 1., false);
        assert_eq!(d.page(0), Some(3));
        assert!(d.zoom() < zoom);

        // A drag goes far at once, also with a pen.
        drop(d);
        let mut d = v.with(&["Library/本.pdf"]);
        let card = d.layout.cards.len() - 1;
        let [a, b] = d.slider(card).unwrap();
        d.press(a.0, a.1, Tool::Note, None);
        for (t, page) in [(50. / 99., 50), (2., 99), (93. / 99., 93)] {
            d.drag(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, None);
            assert_eq!(d.page(card), Some(page));
        }
        d.release(0., 0.);
        assert_eq!(d.page(card), Some(93));
    }
    #[test]
    fn the_buttons_go_to_the_next_page_wherever_it_lies() {
        let (_v, mut d) = short();
        d.open_page(0, 1);
        d.take_page(0, 0., 1.5);
        assert_eq!(d.stacks_now(), "a0 a2* a3 | b0* b1 | a1*");
        d.open_page(0, 0);
        let place = d.view().screen(d.rect(0));
        let near = |a: Rect, b: Rect| (a.x - b.x).hypot(a.y - b.y) < 0.01 && a.w == b.w;
        // From the stack to the page beside it, and on to page 2 in the stack.
        d.click(0, Action::Next);
        assert_eq!(d.stacks_now(), "a0* a2 a3 | b0* b1 | a1*");
        d.arrive();
        assert!(near(d.view().screen(d.rect(2)), place));
        let button = d
            .strip(2)
            .1
            .iter()
            .find(|(a, _)| *a == Action::Next)
            .unwrap()
            .1;
        let at = (button.x + 5., button.y + 5.);
        d.press(at.0, at.1, Tool::Hand, None);
        d.release(at.0, at.1);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* | a0 a2* a3");
        // The camera is still on its way, but the next press already reaches the button.
        assert!(d.anim.is_some());
        d.press(at.0, at.1, Tool::Hand, None);
        d.release(at.0, at.1);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* | a0 a2 a3*");
        assert!(near(d.view().screen(d.rect(2)), place));
        // The keys do the same for the page in the middle of the window.
        let r = d.rect(2);
        d.center(r.x + r.w / 2., r.y + r.h / 2.);
        d.turn(-1);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* | a0 a2* a3");
        d.turn(-1);
        assert_eq!(d.stacks_now(), "b0* b1 | a0 a2* a3 | a1*");
        d.turn(-1);
        assert_eq!(d.stacks_now(), "b0* b1 | a1* | a0* a2 a3");
    }
    #[test]
    fn a_pdf_comes_back_with_the_pages_that_are_missing() {
        let (v, mut d) = short();
        d.take_page(0, 0., 1.5);
        let steps = d.undo.len();
        d.add(v.root.join("Library/a.pdf"));
        assert_eq!(d.stacks_now(), "a1* a2 a3 | b0* b1 | a0*");
        assert_eq!(d.undo.len(), steps, "nothing is missing");
        d.anim = None;
        d.click(0, Action::Close);
        assert_eq!(d.stacks_now(), "b0* b1 | a0*");
        assert_eq!(d.neighbour(1, 1), None);
        d.add(v.root.join("Library/a.pdf"));
        assert_eq!(d.stacks_now(), "b0* b1 | a0* | a1* a2 a3");
    }
    #[test]
    fn new_pages_follow_the_page_before_them() {
        let (v, mut d) = short();
        d.open_page(0, 1);
        d.take_page(0, 0., 1.5);
        assert_eq!(d.stacks_now(), "a0 a2* a3 | b0* b1 | a1*");
        let a = v.root.join("Library/a.pdf");
        fs::write(&a, book(&["0", "1", "new", "2", "3", "last"])).unwrap();
        d.refresh();
        let now = "a0 a3* a4 a5 | b0* b1 | a1* a2";
        assert_eq!(d.stacks_now(), now);
        d.undo();
        assert_eq!(d.stacks_now(), "a0 a1* a2 a3 a4 a5 | b0* b1");
        d.redo();
        assert_eq!(d.stacks_now(), now);
        drop(d);
        let mut d = v.open("Desks/机");
        assert_eq!(d.stacks_now(), now);
        // Pages that the user took away do not come back, and no new ones after them.
        d.set_view(d.fit_view());
        d.click(0, Action::Close);
        fs::write(&a, book(&["0", "1", "new", "2", "3", "last", "end"])).unwrap();
        d.refresh();
        assert_eq!(d.stacks_now(), "b0* b1 | a1* a2");
    }
    #[test]
    fn a_page_that_lies_alone_waits_when_its_pdf_loses_it() {
        let (v, mut d) = short();
        d.open_page(0, 1);
        d.take_page(0, 0., 1.5);
        let a = v.root.join("Library/a.pdf");
        let whole = fs::read(&a).unwrap();
        fs::write(&a, book(&["0", "2", "3"])).unwrap();
        d.refresh();
        assert_eq!(d.stacks_now(), "a0 a1* a2 | b0* b1 | a?*");
        d.touch();
        d.save().unwrap();
        fs::write(&a, whole).unwrap();
        d.refresh();
        assert_eq!(d.stacks_now(), "a0 a2* a3 | b0* b1 | a1*");
        // The PDF itself goes away for a while.
        fs::rename(&a, v.root.join("Library/c.pdf")).unwrap();
        let mut d = v.open("Desks/机");
        assert_eq!(d.stacks_now(), "a? a?* a? | b0* b1 | a?*");
        assert_eq!(d.title(0), "Library/a.pdf");
        fs::rename(v.root.join("Library/c.pdf"), &a).unwrap();
        d.refresh();
        assert_eq!(d.stacks_now(), "a0 a2* a3 | b0* b1 | a1*");
    }
    #[test]
    fn ink_stays_with_what_it_was_written_on() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf", "Desks/机/図.png"]);
        let page = [d.at(0, 0.2, 0.2), d.at(0, 0.4, 0.3)];
        d.stroke(Tool::Note, &page);
        let image = [d.at(1, 0.5, 0.5), d.at(1, 0.6, 0.6)];
        d.stroke(Tool::Note, &image);
        // From the empty desk onto the page.
        let desk = [d.at(0, -0.2, 0.5), d.at(0, 0.2, 0.5)];
        d.stroke(Tool::Note, &desk);
        let count = |d: &Desk| {
            (
                d.page_ink(0),
                d.file(1).unwrap().ink.len(),
                d.layout.ink.len(),
            )
        };
        assert_eq!(count(&d), (1, 1, 1));
        let ends = |s: &Stroke| (s.points[0].2, s.points.last().unwrap().2);
        assert_eq!(ends(&d.layout.ink[0]), (0.25, 1.));

        d.click(0, Action::Next);
        assert_eq!(count(&d), (0, 1, 1));
        d.click(0, Action::Previous);

        // The other history steps of this session, then the ink again after a restart.
        d.click(1, Action::Close);
        assert_eq!(d.layout.cards.len(), 1);
        d.undo();
        assert_eq!(count(&d), (1, 1, 1));
        let before = d.layout.ink[0].points.clone();
        drop(d);
        let mut d = v.open("Desks/机");
        assert_eq!(count(&d), (1, 1, 1));
        for (a, b) in before.iter().zip(&d.layout.ink[0].points) {
            assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01 && a.2 == b.2);
        }
        // The notebook of the PDF still has its history.
        d.undo();
        assert_eq!(count(&d), (0, 1, 1));
        d.redo();
        assert_eq!(count(&d), (1, 1, 1));
    }
    #[test]
    fn undo_goes_back_across_cards_and_pdfs() {
        let v = Vault::new();
        fs::write(v.root.join("Library/別.pdf"), pdf(3)).unwrap();
        let mut d = v.with(&["Library/本.pdf", "Library/別.pdf"]);
        let ids = [0, 1].map(|i| d.layout.cards[i].id);
        let state = |d: &Desk| {
            let [a, b] = ids.map(|id| d.index(id).unwrap());
            let x = d.layout.cards[a].x;
            (d.page_ink(a), d.page_ink(b), d.layout.ink.len(), x)
        };
        let mut states = vec![state(&d)];
        for card in [0, 1, 0] {
            let line = [d.at(card, 0.2, 0.2), d.at(card, 0.4, 0.3)];
            d.stroke(Tool::Note, &line);
            states.push(state(&d));
        }
        d.stroke(Tool::Note, &[(5., 5.), (9., 9.)]);
        states.push(state(&d));
        let grip = d.grip(0);
        d.stroke(Tool::Hand, &[grip, (grip.0 - 80., grip.1)]);
        states.push(state(&d));
        d.run(Command::ClearInk(None));
        states.push(state(&d));
        assert!(states.windows(2).all(|w| w[0] != w[1]));

        for expected in states.iter().rev().skip(1) {
            d.undo();
            assert_eq!(state(&d), *expected);
        }
        for expected in &states[1..] {
            d.redo();
            assert_eq!(state(&d), *expected);
        }
        d.undo();
        d.stroke(Tool::Note, &[(5., 5.), (9., 9.)]);
        assert!(!d.can_redo());
    }
    #[test]
    fn only_the_pdf_pen_reaches_the_exported_file() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf"]);
        d.open_page(0, 4);
        let note = [d.at(0, 0.1, 0.8), d.at(0, 0.3, 0.8)];
        d.stroke(Tool::Note, &note);
        assert!(!d.strip(0).1.iter().any(|(a, _)| *a == Action::Export));
        let outside = [d.at(0, -0.2, 0.5), d.at(0, 0.2, 0.5)];
        d.stroke(Tool::Pdf, &outside);
        // This line leaves the page and stops there.
        let line = [
            d.at(0, 0.5, 0.5),
            d.at(0, 0.6, 0.5),
            d.at(0, 1.2, 0.5),
            d.at(0, 0.5, 0.9),
        ];
        d.stroke(Tool::Pdf, &line);
        let card = d.click(0, Action::Export).unwrap();
        let (_, strokes) = d.export(card).unwrap();
        assert_eq!(
            (strokes.len(), strokes[0].0, strokes[0].1.points.len()),
            (1, 4, 2)
        );

        let copy = v.root.join("Library/書き出し.pdf");
        crate::pdf::export(&v.root.join("Library/本.pdf"), &copy, &strokes, None).unwrap();
        let mut d = v.with(&["Library/書き出し.pdf"]);
        let exported = d.layout.cards.len() - 1;
        d.open_page(exported, 4);
        d.read_page(exported);
        let (_, doc) = d.doc(exported).unwrap();
        let on = |x, y| doc.pages.annotation_at(4, x, y, 1.).is_some();
        assert!(on(0.55 * PAGE_W, 0.5 * PAGE_H));
        assert!(!on(0.2 * PAGE_W, 0.8 * PAGE_H) && !on(0.8 * PAGE_W, 0.5 * PAGE_H));
    }
    #[test]
    fn a_changed_pdf_keeps_its_ink() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf"]);
        let line = [d.at(0, 0.2, 0.2), d.at(0, 0.4, 0.3)];
        d.stroke(Tool::Note, &line);
        let book = v.root.join("Library/本.pdf");
        fs::write(&book, "half a file").unwrap();
        d.refresh();
        assert!(d.doc(0).is_none());
        let mut new = pdf(100);
        new.extend(b"% synchronized\n");
        fs::write(&book, new).unwrap();
        d.refresh();
        assert_eq!(d.page_ink(0), 1);
        d.undo();
        assert_eq!(d.page_ink(0), 0);
    }
    #[test]
    fn a_layout_from_another_device_is_not_overwritten() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf"]);
        let file = v.root.join("Desks/机/.bookmap.json");
        fs::write(&file, "from another device").unwrap();
        d.stroke(Tool::Note, &[(5., 5.), (9., 9.)]);
        assert_eq!(fs::read(&file).unwrap(), b"from another device");
        let copy = d.file.strip_prefix(&v.root).unwrap().to_owned();
        drop(d);
        let d = v.open(copy.to_str().unwrap());
        assert_eq!((d.layout.cards.len(), d.layout.ink.len()), (1, 1));
    }
    #[test]
    fn ink_waits_until_the_desk_can_be_saved() {
        let v = Vault::new();
        let mut d = v.with(&[]);
        let (folder, away) = (v.root.join("Desks/机"), v.root.join("Desks/退避"));
        fs::rename(&folder, &away).unwrap();
        d.stroke(Tool::Note, &[(5., 5.), (9., 9.)]);
        assert_ne!(d.message, "");
        fs::rename(&away, &folder).unwrap();
        d.autosave();
        assert_eq!(d.message, "");
        assert_eq!(v.saved()["ink"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn older_desks_open_at_the_page_that_was_read() {
        let v = Vault::new();
        let old = r#"{
  "cards": [
    {
      "source": {
        "id": null,
        "relative": "本.pdf"
      },
      "x": 0.0,
      "y": 0.0,
      "scroll": 8300.5
    }
  ],
  "cx": 300.0,
  "cy": 385.0,
  "zoom": 1.0,
  "height": 770.0
}"#;
        let file = v.root.join("Desks/古い机.json");
        fs::write(&file, old).unwrap();
        let mut d = v.open("Desks/古い机.json");
        assert_eq!((d.page(0), d.message.as_str()), (Some(10), ""));
        d.save().unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            old,
            "only a change is saved"
        );
        d.click(0, Action::Next);
        d.save().unwrap();
        drop(d);
        let d = v.open("Desks/古い机.json");
        assert_eq!((d.page(0), d.sheets(0)), (Some(11), SHEETS));
    }
    #[test]
    fn older_desks_get_each_page_once() {
        let v = Vault::new();
        let names = ["0", "1", "2", "3"];
        let pdf = v.root.join("Library/a.pdf");
        fs::write(&pdf, book(&names)).unwrap();
        let at = Contents::read(&pdf).unwrap();
        v.open("Desks/机")
            .shelf
            .keep(&at.layout, &at.pages)
            .unwrap();
        let card = |page, single| {
            serde_json::json!({
                "source": { "base": "root", "id": null, "relative": "Library/a.pdf" },
                "x": 0, "y": 0, "scroll": 0, "page": page, "at": at.layout, "single": single,
            })
        };
        let cards = [card(1, false), card(1, true), card(3, true), card(3, true)];
        let desk = serde_json::json!({ "cards": cards, "cx": 0, "cy": 0, "zoom": 1 });
        let file = v.root.join("Desks/机/.bookmap.json");
        fs::write(&file, desk.to_string()).unwrap();
        assert_eq!(v.open("Desks/机").stacks_now(), "a0 a2* | a1* | a3*");
        // The PDF got a page and arrives after the desk.
        fs::remove_file(&pdf).unwrap();
        let mut d = v.open("Desks/机");
        assert_eq!((d.stacks_now().as_str(), d.layout.cards.len()), ("", 4));
        fs::write(&pdf, book(&["new", "0", "1", "2", "3"])).unwrap();
        d.refresh();
        assert_eq!(d.stacks_now(), "a0 a1 a3* | a2* | a4*");
    }
    #[test]
    fn a_desk_with_unreadable_ink_does_not_open() {
        let v = Vault::new();
        let file = v.root.join("Desks/机/.bookmap.json");
        for (ink, ok) in [
            ("1,2,0.5 3,4,1", true),
            ("1,2", false),
            ("1,2,3", false),
            ("1,2,0.5,6", false),
            ("a,2,0.5", false),
            ("", false),
        ] {
            let desk =
                serde_json::json!({ "cards": [], "cx": 0, "cy": 0, "zoom": 1, "ink": [ink] });
            fs::write(&file, desk.to_string()).unwrap();
            let opened = Opened::read(&v.root, &v.root.join("Desks/机"));
            assert_eq!(opened.is_ok(), ok, "{ink}");
        }
    }
    #[test]
    fn files_open_by_content() {
        let tmp = tempfile::tempdir().unwrap();
        let open = |name: &str, bytes: &[u8]| {
            let path = tmp.path().join(name);
            fs::write(&path, bytes).unwrap();
            read(&path, &pango::Context::new())
        };
        let pixels = glib::Bytes::from_static(&[255; 6]);
        let png = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8, &pixels, 6)
            .save_to_png_bytes();
        for name in ["図.png", "拡張子なし", "図.txt"] {
            let Ok(Kind::Image(image)) = open(name, &png) else {
                panic!("{name}")
            };
            assert_eq!((image.width(), image.height()), (2, 1));
        }
        for (name, text) in [
            (
                "訳.md",
                "---\na: b\n---\n# 見出し\n\n**訳** <b> & [[a/b.pdf|原文]]",
            ),
            ("data.json", r#"{"cards": []}"#),
            ("文字.png", "画像ではない"),
            ("空", ""),
        ] {
            let Ok(Kind::Text(layout)) = open(name, text.as_bytes()) else {
                panic!("{name}")
            };
            assert_eq!(layout.text(), text);
            assert!(layout.attributes().is_none());
        }
        for (name, bytes) in [
            ("壊れた.png", &png[..20]),
            ("data.bin", b"\xff\xfe\x80"),
            ("nul.txt", b"a\0b"),
        ] {
            assert!(open(name, bytes).is_err(), "{name}");
        }
    }
    #[test]
    fn images_keep_their_shape() {
        assert_eq!(image_size(50, 25), (600., 300.));
        assert_eq!(image_size(1000, 14000), (100., 1400.));
    }
}
