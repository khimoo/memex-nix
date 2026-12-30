//! The desk: its cards, the ink on it, and what each press and drag does.

use crate::{
    annotations::Id,
    contents::{Contents, PageRef},
    export,
    icons::{IconKind, draw_icon},
    ink::{PdfTarget, Stroke, compact},
    notebook::{Notebook, Shelf},
    pages::{PAGE_H, PAGE_W, Pages},
    pdf::Renderer,
    place::{Place, Source, copy_of, ext},
    view::{CameraAnim, MAX_ZOOM, MIN_ZOOM, Rect, View},
};
use gtk::{gdk, glib, graphene, gsk, pango, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

const WIDTH: f64 = 600.;
const HEIGHT: f64 = 770.;
const GAP: f64 = 28.;
/// The height of a PDF page on the desk.
const PAGE: f64 = WIDTH * PAGE_H / PAGE_W;
/// Older versions scrolled through a PDF in one column with this step.
const SCROLLED_PAGE: f64 = WIDTH * 840. / PAGE_W;
/// How many sheets a stack shows behind its front page, and how far apart.
const SHEETS: i32 = 8;
const SHEET: (f64, f64) = (30., 26.);
/// Screen sizes. They stay the same at every zoom.
const STRIP: f64 = 30.;
const BUTTON: f64 = 28.;
const REACH: f64 = 16.;
const CLICK: f64 = 6.;

const DESK: gdk::RGBA = gdk::RGBA::new(0.102, 0.114, 0.137, 1.);
const TEXT: gdk::RGBA = gdk::RGBA::new(0.96, 0.965, 0.98, 0.9);
const FAINT: gdk::RGBA = gdk::RGBA::new(0.96, 0.965, 0.98, 0.3);

#[derive(Serialize, Deserialize, Clone)]
struct Card {
    source: Source,
    x: f64,
    y: f64,
    scroll: f64,
    /// The page of a PDF that is on top, counted from 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page: Option<i32>,
    /// The state of the PDF that `page` counts in. Older versions did not save it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    near: Vec<String>,
    /// One page that was taken out of a PDF, not the whole stack.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    single: bool,
    /// Ink on an image or a text. Ink on a PDF is in the notebook of the PDF.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "compact")]
    ink: Vec<Stroke>,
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

enum Kind {
    Pdf(PathBuf),
    Image(gdk::Texture),
    Text(pango::Layout),
    Missing(&'static str),
}
struct Content {
    stamp: Option<Stamp>,
    kind: Kind,
    /// The page of the card as the PDF is now. None if the PDF does not have it any more,
    /// or if more than one page could be it.
    page: Option<i32>,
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

/// One step of the history. Cards are counted by their position, so every change to the
/// number of cards must be a step here.
enum Edit {
    /// The PDF keeps the step in its own notebook.
    Pdf(PathBuf),
    Ink(Option<usize>, Stroke),
    Clear(Option<usize>, Vec<Stroke>),
    Add(Card),
    Remove(usize, Card),
    Move(usize, (f64, f64), (f64, f64)),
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
    Preview,
    Slider(usize),
    Title(usize),
    Button(usize, Action),
    Body(usize),
}

/// The page that the slider of a stack lifts out.
#[derive(Clone, Copy)]
struct Preview {
    card: usize,
    page: i32,
}
struct Writing {
    card: Option<usize>,
    stroke: Stroke,
    /// PDF ink stops where it leaves the page.
    stopped: bool,
}
enum Grab {
    None,
    Pan {
        at: (f64, f64),
        from: (f64, f64),
    },
    Card {
        card: usize,
        at: (f64, f64),
        from: (f64, f64),
        new: bool,
    },
    Pull {
        at: (f64, f64),
        area: Rect,
        page: Preview,
    },
    Slide(usize),
    Press(usize, Action),
    Write(Writing),
}
pub enum Command {
    Hide(PathBuf, Id),
    ClearNotes(PathBuf),
    ClearInk(Option<usize>),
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
    /// One for each card of the layout.
    contents: Vec<Content>,
    docs: HashMap<PathBuf, Doc>,
    /// Where the notebooks of the PDFs are.
    shelf: Shelf,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    context: pango::Context,
    size: (f64, f64),
    anim: Option<CameraAnim>,
    dirty: bool,
    preview: Option<Preview>,
    grab: Grab,
    wheel: f64,
    pub selected: Option<(usize, Id)>,
    pub message: String,
}

impl Desk {
    pub fn new(desk: Opened, data: PathBuf, context: pango::Context) -> Self {
        let cards = desk.layout.cards.len();
        let mut d = Self {
            shelf: Shelf::new(&desk.place, &data),
            place: desk.place,
            file: desk.file,
            base: desk.base,
            layout: desk.layout,
            changed: false,
            unsaved: false,
            contents: vec![],
            docs: HashMap::new(),
            undo: vec![],
            redo: vec![],
            context,
            size: (0., 0.),
            anim: None,
            dirty: true,
            preview: None,
            grab: Grab::None,
            wheel: 0.,
            selected: None,
            message: String::new(),
        };
        for i in 0..cards {
            let content = d.load(i);
            d.contents.push(content);
        }
        d
    }

    // --- Files ---

    pub fn save(&mut self) -> Result<(), String> {
        self.save_notes()?;
        if !self.changed {
            return Ok(());
        }
        for doc in self.docs.values() {
            let layout = Some(&doc.contents.layout);
            if self.layout.cards.iter().any(|c| c.at.as_ref() == layout) {
                self.shelf.keep(&doc.contents)?;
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

    fn load(&mut self, i: usize) -> Content {
        let path = self.layout.cards[i].source.resolve(&self.place);
        let Some(stamp) = path.and_then(Stamp::new) else {
            return Content {
                stamp: None,
                kind: Kind::Missing("資料が見つかりません"),
                page: None,
            };
        };
        let kind = if ext(&stamp.path) == "pdf" {
            self.open_pdf(&stamp)
        } else {
            read(&stamp.path, &self.context)
        };
        let kind = kind.unwrap_or_else(Kind::Missing);
        let page = match &kind {
            Kind::Pdf(path) => self.find_page(i, &path.clone()),
            _ => None,
        };
        Content {
            stamp: Some(stamp),
            kind,
            page,
        }
    }
    /// Finds the page of a card in the PDF as it is now.
    fn find_page(&mut self, i: usize, path: &Path) -> Option<i32> {
        let contents = &self.docs.get(path)?.contents;
        let card = &mut self.layout.cards[i];
        if card.at.is_none() {
            // An older version saved this card with the number alone.
            let scrolled = ((card.scroll + self.layout.height / 2.) / SCROLLED_PAGE) as usize;
            let last = contents.pages.len() - 1;
            let page = card.page.map_or(scrolled.min(last), |page| page as usize);
            let notes = self.docs[path].notes.as_ref();
            if page > last || notes.is_ok_and(|n| !n.is_certain(page)) {
                return None;
            }
            self.set_page(i, path, page as i32);
            return Some(page as i32);
        }
        let page = PageRef {
            at: card.at.clone()?,
            page: card.page.unwrap_or(0) as usize,
            near: card.near.clone(),
        };
        self.shelf.find(&page, contents).map(|page| page as i32)
    }
    /// Points a card to a page of the PDF as it is now.
    fn set_page(&mut self, i: usize, path: &Path, page: i32) {
        let PageRef { at, near, .. } = self.docs[path].contents.refer(page as usize);
        let card = &mut self.layout.cards[i];
        (card.page, card.at, card.near) = (Some(page), Some(at), near);
        self.touch();
    }
    fn open_pdf(&mut self, stamp: &Stamp) -> Result<Kind, &'static str> {
        let path = &stamp.path;
        if self.docs.get(path).is_none_or(|d| d.stamp != *stamp) {
            let failed = |_| "PDFを開けませんでした";
            let source = export::Source::new(path).map_err(|_| "PDFを開けませんでした")?;
            let mut pages = Pages::new(Renderer::open(path).map_err(failed)?);
            let contents = Contents::read(path).map_err(failed)?;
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
        Ok(Kind::Pdf(path.clone()))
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
        for i in 0..self.contents.len() {
            let known = self.contents[i].stamp.clone();
            let same = match &known {
                Some(s) => Stamp::new(s.path.clone()) == known,
                None => self.layout.cards[i].source.resolve(&self.place).is_none(),
            };
            if !same {
                self.contents[i] = self.load(i);
                self.dirty = true;
            }
        }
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
        for i in 0..self.contents.len() {
            if let (Kind::Pdf(path), None) = (&self.contents[i].kind, self.contents[i].page) {
                self.contents[i].page = self.find_page(i, &path.clone());
                self.dirty |= self.contents[i].page.is_some();
            }
        }
    }

    // --- Cards ---

    fn insert(&mut self, i: usize, card: Card) {
        self.layout.cards.insert(i, card);
        let content = self.load(i);
        self.contents.insert(i, content);
    }
    fn take(&mut self, i: usize) -> Card {
        self.preview = None;
        self.selected = None;
        self.contents.remove(i);
        self.layout.cards.remove(i)
    }
    pub fn add(&mut self, path: PathBuf, at: Option<(f64, f64)>) {
        let source = match Source::new(&self.place, &path) {
            Ok(s) => s,
            Err(e) => return self.say(&e),
        };
        self.say("");
        // A Library file can be on the desk with either base.
        let path = source.resolve(&self.place);
        let same = |c: &Card| !c.single && c.source.resolve(&self.place) == path;
        if let Some(i) = self.layout.cards.iter().position(same) {
            let r = self.rect(i);
            (self.layout.cx, self.layout.cy) = (r.x + r.w / 2., r.y + r.h / 2.);
            self.touch();
            return;
        }
        let (x, y) = match at {
            Some((x, y)) => {
                let (x, y) = self.view().world(x, y);
                (x - WIDTH / 2., y)
            }
            None => {
                let ends = (0..self.contents.len()).map(|i| self.extent(i).right() + GAP);
                (ends.fold(0., f64::max), 0.)
            }
        };
        let card = Card {
            source,
            x,
            y,
            scroll: 0.,
            page: None,
            at: None,
            near: vec![],
            single: false,
            ink: vec![],
        };
        let i = self.contents.len();
        self.insert(i, card);
        self.open_at(i, 0);
        self.record(Edit::Add(self.layout.cards[i].clone()));
        if at.is_none() {
            self.fit()
        }
    }
    /// How wide a newly added card is, with the space after it.
    pub fn last_width(&self) -> f64 {
        let last = self.contents.len().checked_sub(1);
        last.map_or(0., |i| (self.extent(i).w + GAP) * self.layout.zoom)
    }
    fn doc(&self, i: usize) -> Option<(&PathBuf, &Doc)> {
        match &self.contents[i].kind {
            Kind::Pdf(path) => self.docs.get_key_value(path),
            _ => None,
        }
    }
    fn pages(&self, i: usize) -> i32 {
        self.doc(i).map_or(0, |(_, d)| d.pages.pdf.pages)
    }
    fn page(&self, i: usize) -> i32 {
        let saved = self.layout.cards[i].page.unwrap_or(0);
        let last = (self.pages(i) - 1).max(0);
        self.contents[i].page.unwrap_or(saved.clamp(0, last))
    }
    /// Whether a PDF does not have the page of this card any more, or not for certain.
    fn is_lost(&self, i: usize) -> bool {
        self.doc(i).is_some() && self.contents[i].page.is_none()
    }
    fn turn_to(&mut self, i: usize, page: i32) {
        let page = page.clamp(0, (self.pages(i) - 1).max(0));
        if page != self.page(i) || self.is_lost(i) {
            self.open_at(i, page);
        }
    }
    fn open_at(&mut self, i: usize, page: i32) {
        let Some((path, _)) = self.doc(i) else { return };
        self.set_page(i, &path.clone(), page);
        self.contents[i].page = Some(page);
        self.selected = None;
    }
    /// Turns the preview, or the page in the middle of the window.
    pub fn turn(&mut self, by: i32) {
        if self.busy() {
            return;
        }
        if let Some(Preview { card, page }) = self.preview {
            let page = (page + by).clamp(0, self.pages(card) - 1);
            self.preview = Some(Preview { card, page });
            self.dirty = true;
        } else if let Hit::Body(i) = self.hit(self.size.0 / 2., self.size.1 / 2.) {
            self.turn_to(i, self.page(i) + by);
        }
    }
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }
    /// Puts the preview back. Returns false if there is none.
    pub fn dismiss(&mut self) -> bool {
        self.dirty |= self.preview.is_some();
        self.preview.take().is_some()
    }

    // --- Geometry ---

    fn rect(&self, i: usize) -> Rect {
        let c = &self.layout.cards[i];
        let (w, h) = match &self.contents[i].kind {
            Kind::Pdf(_) => (WIDTH, PAGE),
            Kind::Image(image) => image_size(image.width(), image.height()),
            _ => (WIDTH, self.layout.height),
        };
        Rect::new(c.x, c.y, w, h)
    }
    /// The number of sheets behind the front page.
    fn sheets(&self, i: usize) -> i32 {
        let single = self.layout.cards[i].single;
        if single {
            0
        } else {
            (self.pages(i) - 1).clamp(0, SHEETS)
        }
    }
    fn extent(&self, i: usize) -> Rect {
        let (r, n) = (self.rect(i), self.sheets(i) as f64);
        Rect::new(r.x, r.y, r.w + n * SHEET.0, r.h + n * SHEET.1)
    }
    fn scroll_limit(&self, i: usize) -> f64 {
        match &self.contents[i].kind {
            Kind::Text(t) => (t.pixel_size().1 as f64 + 70. - self.layout.height).max(0.),
            _ => 0.,
        }
    }
    fn scrolled(&self, i: usize) -> f64 {
        self.layout.cards[i].scroll.min(self.scroll_limit(i))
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
        match self.doc(i) {
            Some(_) => page_frame(r),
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
    /// The two ends of the slider of a stack on the screen.
    fn slider(&self, i: usize) -> Option<[(f64, f64); 2]> {
        let n = self.sheets(i) as f64;
        let (r, v) = (self.rect(i), self.view());
        let end = |k: f64| {
            let (x, y) = (r.x + k * SHEET.0 - 8., r.bottom() + k * SHEET.1 + 24.);
            (v.x + x * v.z, v.y + y * v.z)
        };
        (n > 0.).then(|| [end(0.), end(n)])
    }
    fn slide(&mut self, i: usize, x: f64, y: f64) {
        let Some([a, b]) = self.slider(i) else { return };
        let page = (along(a, b, x, y) * (self.pages(i) - 1) as f64).round() as i32;
        self.preview = Some(Preview { card: i, page });
        self.dirty = true;
    }
    /// The lifted page is beside its stack, large enough to read and inside the window.
    fn preview_area(&self, p: Preview) -> Rect {
        let (vw, vh) = self.size;
        let r = self.view().screen(self.rect(p.card));
        let z = (r.w / WIDTH).max(0.45);
        let z = z.min(vw * 0.6 / WIDTH).min((vh - 150.) / PAGE).max(0.05);
        let (w, h) = (WIDTH * z, PAGE * z);
        Rect::new(
            (r.right() + 14.).min(vw - w - 16.).max(16.),
            (r.y - 36.).min(vh - h - 110.).max(16.),
            w,
            h,
        )
    }
    pub fn hit(&self, x: f64, y: f64) -> Hit {
        if self
            .preview
            .is_some_and(|p| self.preview_area(p).contains(x, y))
        {
            return Hit::Preview;
        }
        let v = self.view();
        for i in (0..self.contents.len()).rev() {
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
            Hit::Preview => "ドラッグして机に置く。クリックで束の表に出す".into(),
            Hit::Slider(_) => "ドラッグしてページを探す".into(),
            Hit::Button(_, Action::Previous) => "前のページ（PageUp）".into(),
            Hit::Button(_, Action::Next) => "次のページ（PageDown）".into(),
            Hit::Button(_, Action::Export) => "PDFを書き出す".into(),
            Hit::Button(_, Action::Close) => "机から外す".into(),
            Hit::Title(i) => {
                let stamp = self.contents[i].stamp.as_ref()?;
                stamp.path.to_string_lossy().into_owned()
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
        let cards = (0..self.contents.len()).map(|i| self.extent(i));
        let ink = self.layout.ink.iter().map(|s| s.bounds());
        cards.chain(ink).reduce(Rect::union)
    }
    /// The cards for the minimap, and whether they have ink.
    pub fn overview(&self) -> impl Iterator<Item = (Rect, bool)> {
        (0..self.contents.len()).map(|i| {
            let inked = match self.doc(i) {
                Some((_, d)) => {
                    let page = self.contents[i].page;
                    let mut ink = d.notes.iter().flat_map(|n| n.strokes());
                    ink.any(|(p, _)| Some(p) == page)
                }
                None => !self.layout.cards[i].ink.is_empty(),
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
            Hit::Preview | Hit::Slider(_) if self.preview.is_some() && !zoom => {
                self.wheel += dy;
                let pages = self.wheel.trunc();
                self.wheel -= pages;
                self.turn(pages as i32);
            }
            Hit::Body(i) if !zoom && self.scroll_limit(i) > 0. => {
                let to = self.scrolled(i) + dy * 74. / self.layout.zoom;
                self.layout.cards[i].scroll = to.clamp(0., self.scroll_limit(i));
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
    pub fn panning(&self) -> bool {
        matches!(self.grab, Grab::Pan { .. })
    }
    pub fn writing(&self) -> bool {
        matches!(self.grab, Grab::Write(_))
    }
    pub fn press(&mut self, x: f64, y: f64, tool: Tool, pressure: Option<f64>) {
        if self.busy() {
            return;
        }
        let at = (x, y);
        let hit = match tool {
            Tool::Pan => Hit::Desk,
            _ => self.hit(x, y),
        };
        if tool != Tool::Pan && !matches!(hit, Hit::Preview | Hit::Slider(_)) {
            self.dismiss();
        }
        self.anim = None;
        self.grab = match hit {
            Hit::Preview => match self.preview {
                Some(page) => Grab::Pull {
                    at,
                    area: self.preview_area(page),
                    page,
                },
                None => Grab::None,
            },
            Hit::Slider(i) => {
                self.slide(i, x, y);
                Grab::Slide(i)
            }
            Hit::Title(card) => Grab::Card {
                card,
                at,
                from: (self.layout.cards[card].x, self.layout.cards[card].y),
                new: false,
            },
            Hit::Button(i, action) => Grab::Press(i, action),
            Hit::Body(_) | Hit::Desk if matches!(tool, Tool::Pan | Tool::Hand) => Grab::Pan {
                at,
                from: (self.layout.cx, self.layout.cy),
            },
            Hit::Body(i) => self.start_writing(Some(i), at, tool),
            Hit::Desk => self.start_writing(None, at, tool),
        };
        self.write(x, y, pressure);
    }
    fn start_writing(&mut self, card: Option<usize>, at: (f64, f64), tool: Tool) -> Grab {
        if card.is_some_and(|i| self.is_lost(i)) {
            return Grab::None;
        }
        let doc = card.and_then(|i| Some((self.doc(i)?.1, self.page(i))));
        if let Some((Err(e), _)) = doc.map(|(d, p)| (d.notes.as_ref(), p)) {
            let e = e.clone();
            self.say(&e);
            return Grab::None;
        }
        let target = if tool == Tool::Pdf {
            let (x, y) = self.frame(card).world(at.0, at.1);
            let target = doc.and_then(|(d, page)| {
                let bounds = *d.pages.pdf.bounds.get(&page)?;
                Some(PdfTarget::new(bounds))
            });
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
        let z = self.layout.zoom;
        match &self.grab {
            Grab::None | Grab::Press(..) => {}
            Grab::Write(_) => self.write(x, y, pressure),
            &Grab::Slide(i) => self.slide(i, x, y),
            &Grab::Pan { at, from } => {
                self.layout.cx = from.0 - (x - at.0) / z;
                self.layout.cy = from.1 - (y - at.1) / z;
                self.touch();
            }
            &Grab::Card { card, at, from, .. } => {
                let c = &mut self.layout.cards[card];
                c.x = from.0 + (x - at.0) / z;
                c.y = from.1 + (y - at.1) / z;
                self.touch();
            }
            &Grab::Pull { at, area, page } => {
                if (x - at.0).hypot(y - at.1) < CLICK {
                    return;
                }
                // The page leaves the preview under the pointer, at the size of the desk.
                let (wx, wy) = self.view().world(x, y);
                let from = (
                    wx - (at.0 - area.x) / area.w * WIDTH,
                    wy - (at.1 - area.y) / area.h * PAGE,
                );
                let Some((_, doc)) = self.doc(page.card) else {
                    return;
                };
                let PageRef { at, near, .. } = doc.contents.refer(page.page as usize);
                let card = Card {
                    x: from.0,
                    y: from.1,
                    page: Some(page.page),
                    at: Some(at),
                    near,
                    single: true,
                    ..self.layout.cards[page.card].clone()
                };
                let i = self.contents.len();
                self.insert(i, card);
                self.preview = None;
                self.grab = Grab::Card {
                    card: i,
                    at: (x, y),
                    from,
                    new: true,
                };
                self.touch();
            }
        }
    }
    /// Ends a press. Returns the card whose PDF the user wants to export.
    pub fn release(&mut self, x: f64, y: f64) -> Option<usize> {
        match std::mem::replace(&mut self.grab, Grab::None) {
            Grab::None | Grab::Pan { .. } | Grab::Slide(_) => {}
            Grab::Write(w) => self.finish(w),
            Grab::Pull { page, .. } => {
                self.preview = None;
                self.dirty = true;
                self.turn_to(page.card, page.page);
            }
            Grab::Card {
                card, from, new, ..
            } => {
                let c = &self.layout.cards[card];
                let to = (c.x, c.y);
                if new {
                    self.record(Edit::Add(c.clone()));
                } else if from != to {
                    self.record(Edit::Move(card, from, to));
                }
            }
            Grab::Press(i, action) if self.hit(x, y) == Hit::Button(i, action) => match action {
                Action::Previous => self.turn_to(i, self.page(i) - 1),
                Action::Next => self.turn_to(i, self.page(i) + 1),
                Action::Export => return Some(i),
                Action::Close => {
                    let card = self.take(i);
                    self.record(Edit::Remove(i, card));
                }
            },
            Grab::Press(..) => {}
        }
        None
    }
    fn finish(&mut self, w: Writing) {
        if w.stroke.points.is_empty() {
            return;
        }
        let pdf = w
            .card
            .and_then(|i| Some((self.doc(i)?.0.clone(), self.page(i))));
        match pdf {
            Some((path, page)) => {
                if let Some(notes) = self.notes(&path) {
                    notes.add(page, w.stroke);
                    self.record(Edit::Pdf(path));
                }
            }
            None => {
                self.ink(w.card).push(w.stroke.clone());
                self.record(Edit::Ink(w.card, w.stroke));
            }
        }
    }
    fn notes(&mut self, path: &Path) -> Option<&mut Notebook> {
        self.docs.get_mut(path)?.notes.as_mut().ok()
    }
    /// The ink that the desk file holds.
    fn ink(&mut self, card: Option<usize>) -> &mut Vec<Stroke> {
        match card {
            Some(i) => &mut self.layout.cards[i].ink,
            None => &mut self.layout.ink,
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
        self.dismiss();
        if let Some(edit) = self.undo.pop() {
            let edit = match edit {
                Edit::Pdf(path) => {
                    if let Some(notes) = self.notes(&path) {
                        notes.undo();
                    }
                    Edit::Pdf(path)
                }
                Edit::Ink(card, stroke) => {
                    self.ink(card).pop();
                    Edit::Ink(card, stroke)
                }
                Edit::Clear(card, strokes) => {
                    *self.ink(card) = strokes.clone();
                    Edit::Clear(card, strokes)
                }
                Edit::Add(_) => Edit::Add(self.take(self.contents.len() - 1)),
                Edit::Remove(i, card) => {
                    self.insert(i, card.clone());
                    Edit::Remove(i, card)
                }
                Edit::Move(i, from, to) => {
                    (self.layout.cards[i].x, self.layout.cards[i].y) = from;
                    Edit::Move(i, from, to)
                }
            };
            self.redo.push(edit);
            self.settle();
        }
    }
    pub fn redo(&mut self) {
        if self.busy() {
            return;
        }
        self.dismiss();
        if let Some(edit) = self.redo.pop() {
            let edit = match edit {
                Edit::Pdf(path) => {
                    if let Some(notes) = self.notes(&path) {
                        notes.redo();
                    }
                    Edit::Pdf(path)
                }
                Edit::Ink(card, stroke) => {
                    self.ink(card).push(stroke.clone());
                    Edit::Ink(card, stroke)
                }
                Edit::Clear(card, strokes) => {
                    self.ink(card).clear();
                    Edit::Clear(card, strokes)
                }
                Edit::Add(card) => {
                    self.insert(self.contents.len(), card.clone());
                    Edit::Add(card)
                }
                Edit::Remove(i, _) => Edit::Remove(i, self.take(i)),
                Edit::Move(i, from, to) => {
                    (self.layout.cards[i].x, self.layout.cards[i].y) = to;
                    Edit::Move(i, from, to)
                }
            };
            self.undo.push(edit);
            self.settle();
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
        let pdf = card.and_then(|i| Some((i, self.doc(i)?)));
        if let Some((i, (path, doc))) = pdf {
            let Ok(notes) = &doc.notes else {
                return commands;
            };
            let (page, frame) = (self.page(i), self.frame(card));
            if self.is_lost(i) {
                return commands;
            }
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
        } else if !self.ink(card).is_empty() {
            let label = match card {
                Some(_) => "この資料の手書きをすべて消す",
                None => "机の手書きをすべて消す",
            };
            commands.push((label.into(), Command::ClearInk(card)));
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
                let bounds = self
                    .docs
                    .get(&path)
                    .and_then(|d| d.pages.pdf.bounds.get(&page));
                let bounds = bounds.copied();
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
                let strokes = std::mem::take(self.ink(card));
                self.record(Edit::Clear(card, strokes));
            }
        }
    }
    /// The PDF of a card with the strokes to write into a copy of it.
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
        let shown: Vec<_> = (0..self.contents.len())
            .filter(|&i| {
                let around = v.screen(self.extent(i)).grow(2. * STRIP);
                around.overlap(window).is_some()
            })
            .collect();
        // The sheets lie below every front page, so a wide stack never covers its neighbour.
        for &i in &shown {
            let r = self.rect(i);
            for k in (1..=self.sheets(i)).rev() {
                let k = k as f64;
                let sheet = Rect::new(r.x + k * SHEET.0, r.y + k * SHEET.1, r.w, r.h);
                sheet_of_paper(snap, v.screen(sheet), 0.93 - 0.012 * k as f32);
            }
        }
        for &i in &shown {
            let area = v.screen(self.rect(i));
            sheet_of_paper(snap, area, 0.975);
            let page = self.page(i);
            match &self.contents[i].kind {
                Kind::Pdf(_) if self.is_lost(i) => {
                    let dark = gdk::RGBA::new(0.13, 0.16, 0.19, 1.);
                    let error = "PDFが変わり、ここにあったページを特定できません";
                    let layout = self.label(error, 13., area.w - 24.);
                    text(snap, &layout, area.x + 12., area.y + 12., &dark);
                }
                Kind::Pdf(path) => {
                    let path = path.clone();
                    self.draw_page(snap, &path, page, area, scale);
                }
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
                    snap.append_layout(layout, &gdk::RGBA::new(0.13, 0.16, 0.19, 1.));
                    snap.restore();
                    snap.pop();
                }
                Kind::Missing(error) => {
                    let dark = gdk::RGBA::new(0.13, 0.16, 0.19, 1.);
                    let layout = self.label(error, 13., area.w - 24.);
                    text(snap, &layout, area.x + 12., area.y + 12., &dark);
                }
            }
            if !self.layout.cards[i].ink.is_empty() && self.doc(i).is_none() {
                if let Some(clip) = area.overlap(window) {
                    let ink = self.layout.cards[i].ink.iter();
                    draw_ink(snap, ink, self.frame(Some(i)), clip);
                }
            }
            self.draw_strip(snap, i);
            self.draw_slider(snap, i);
        }
        draw_ink(snap, self.layout.ink.iter(), v, window);
        if let Some(p) = self.preview {
            let area = self.preview_area(p);
            sheet_of_paper(snap, area, 0.975);
            if let Some((path, doc)) = self.doc(p.card) {
                let (path, pages) = (path.clone(), doc.pages.pdf.pages);
                self.draw_page(snap, &path, p.page, area, scale);
                let label = format!("{} / {pages} ページ", p.page + 1);
                let label = self.label(&label, 15., 200.);
                let (w, h) = label.pixel_size();
                let y = area.bottom() + 10.;
                let pill = Rect::new(area.right() - w as f64 - 20., y, w as f64 + 20., 28.);
                let pill = gsk::RoundedRect::from_rect(pill.into(), 9.);
                snap.push_rounded_clip(&pill);
                snap.append_color(&gdk::RGBA::new(0.08, 0.09, 0.11, 0.9), pill.bounds());
                snap.pop();
                let x = area.right() - w as f64 - 10.;
                text(snap, &label, x, y + (28. - h as f64) / 2., &TEXT);
            }
        }
        for doc in self.docs.values_mut() {
            doc.pages.end(self.dirty);
        }
        self.dirty = false;
    }
    fn draw_page(&mut self, snap: &gtk::Snapshot, path: &Path, page: i32, area: Rect, scale: i32) {
        let window = Rect::new(0., 0., self.size.0, self.size.1);
        let Some(doc) = self.docs.get_mut(path) else {
            return;
        };
        if area.overlap(window).is_some() {
            doc.pages.draw(snap, page, area, self.size, scale);
        }
        if let Ok(notes) = &doc.notes {
            let ink = notes.strokes().filter(|(p, _)| *p == page);
            draw_ink(snap, ink.map(|(_, s)| s), page_frame(area), window);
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
        let (pages, page) = (self.pages(i), self.page(i));
        let count = (pages > 0).then(|| format!("{} / {pages}", page + 1));
        let count = count.map(|t| self.label(&t, 12., 90.));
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
                    Action::Previous => (IconKind::Previous, page > 0),
                    Action::Next => (IconKind::Next, page + 1 < pages),
                    Action::Export => (IconKind::Export, true),
                    Action::Close => (IconKind::Close, true),
                };
                draw_icon(&cr, icon, r.grow(-7.), if on { TEXT } else { FAINT });
            }
        }
    }
    fn draw_slider(&self, snap: &gtk::Snapshot, i: usize) {
        let Some([a, b]) = self.slider(i) else { return };
        let area = Rect::new(a.0, a.1, b.0 - a.0, b.1 - a.1).grow(REACH);
        let Some(area) = area.overlap(Rect::new(0., 0., self.size.0, self.size.1)) else {
            return;
        };
        let page = match self.preview {
            Some(p) if p.card == i => p.page,
            _ => self.page(i),
        };
        let t = page as f64 / (self.pages(i) - 1) as f64;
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
        c.arc(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, 8., 0., full);
        c.set_source_rgb(1., 0.48, 0.39);
        let _ = c.fill();
    }
    fn title(&self, i: usize) -> String {
        let relative = &self.layout.cards[i].source.relative;
        match (&self.contents[i].kind, &self.contents[i].stamp) {
            (Kind::Missing(_), _) | (_, None) => relative.to_string_lossy().into_owned(),
            (_, Some(stamp)) if relative.as_os_str().is_empty() => {
                let folder = stamp.path.parent().and_then(|p| p.file_name());
                folder.unwrap_or_default().to_string_lossy().into_owned()
            }
            (_, Some(stamp)) => title(&stamp.path),
        }
    }
    /// Draws what changes while the desk below it stays the same.
    pub fn draw_overlay(&self, c: &gtk::cairo::Context) {
        if let Some((i, id)) = &self.selected {
            if let Some((_, doc)) = self.doc(*i) {
                if let Some(r) = doc.pages.annotation(id) {
                    let area = self.view().screen(self.rect(*i));
                    let z = area.w / PAGE_W;
                    let r = Rect::new(area.x + r.x * z, area.y + r.y * z, r.w * z, r.h * z);
                    let r = r.grow(3.);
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
/// Maps the coordinates of a PDF page to the screen.
fn page_frame(area: Rect) -> View {
    View {
        x: area.x,
        y: area.y,
        z: area.w / PAGE_W,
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
fn sheet_of_paper(snap: &gtk::Snapshot, area: Rect, light: f32) {
    let outline = gsk::RoundedRect::from_rect(area.into(), 0.);
    let blur = (area.w as f32 * 0.03).min(14.);
    let shadow = gdk::RGBA::new(0., 0., 0., 0.38);
    snap.append_outset_shadow(&outline, &shadow, 0., blur * 0.3, 0., blur);
    snap.append_color(
        &gdk::RGBA::new(light, light, light - 0.01, 1.),
        &area.into(),
    );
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
        book_with(names, "")
    }
    /// `catalog` goes into the root object of the file.
    pub fn book_with(names: &[impl AsRef<str>], catalog: &str) -> Vec<u8> {
        let pages = names.len();
        let kids: String = (0..pages).map(|i| format!("{} 0 R ", i + 3)).collect();
        let mut objects = vec![
            format!("<</Type/Catalog/Pages 2 0 R{catalog}>>"),
            format!("<</Type/Pages/Count {pages}/Kids[{kids}]>>"),
        ];
        objects.extend((0..pages).map(|i| {
            let (content, font) = (pages + 3 + i, 2 * pages + 3);
            format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<</Font<</F {font} 0 R>>>>/Contents {content} 0 R>>")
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
                d.add(self.root.join(file), None);
            }
            d.set_view(d.fit_view());
            d.anim = None;
            assert_eq!(d.message, "");
            d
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
            let page = self.contents[card].page;
            let ink = doc.notes.as_ref().unwrap().strokes();
            ink.filter(|(p, _)| Some(*p) == page).count()
        }
        /// Waits until the renderer has read a page, as the first frame does.
        pub fn read_page(&mut self, card: usize) {
            let (path, page) = (self.doc(card).unwrap().0.clone(), self.page(card));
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
                if doc.pages.pdf.bounds.contains_key(&page) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("the page was not read");
        }
    }

    #[test]
    fn a_page_leaves_the_stack_as_a_reference_to_the_same_pdf() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf"]);
        let [a, b] = d.slider(0).unwrap();
        d.press(a.0, a.1, Tool::Hand, None);
        for (t, page) in [(0.5, 50), (2., 99), (93. / 99., 93)] {
            d.drag(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, None);
            assert_eq!(d.preview.unwrap().page, page);
        }
        d.release(b.0, b.1);
        assert_eq!(d.page(0), 0, "the stack itself does not turn");

        let r = d.preview_area(d.preview.unwrap());
        assert_eq!(d.hit(r.x + 20., r.y + 20.), Hit::Preview);
        d.press(r.x + 20., r.y + 20., Tool::Hand, None);
        d.drag(r.x + 80., r.y + 300., None);
        d.drag(r.x + 90., r.y + 320., None);
        d.release(r.x + 90., r.y + 320.);
        assert!(!d.previewing());
        let saved = v.saved();
        let cards = saved["cards"].as_array().unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0]["source"], cards[1]["source"]);
        assert_eq!(cards[1]["source"]["relative"], "Library/本.pdf");
        assert_eq!(
            (&cards[1]["page"], &cards[1]["single"]),
            (&93.into(), &true.into())
        );

        let mut d = v.open("Desks/机");
        assert_eq!((d.page(1), d.sheets(1)), (93, 0));
        d.click(1, Action::Next);
        assert_eq!((d.page(0), d.page(1)), (0, 94));
        d.click(1, Action::Previous);
        d.click(1, Action::Previous);
        assert_eq!((d.page(0), d.page(1)), (0, 92));
        // The same PDF again goes to its stack and not to a page of it.
        d.add(v.root.join("Library/本.pdf"), None);
        assert_eq!(d.contents.len(), 2);
    }
    #[test]
    fn a_click_on_the_preview_turns_the_stack() {
        let v = Vault::new();
        let mut d = v.with(&["Library/本.pdf"]);
        let [a, b] = d.slider(0).unwrap();
        // A pen works the slider, too, instead of writing on it.
        d.stroke(Tool::Note, &[a, b]);
        assert_eq!((d.preview.unwrap().page, d.can_undo()), (99, true));
        d.turn(-1);
        let r = d.preview_area(d.preview.unwrap());
        d.stroke(Tool::Hand, &[(r.x + 9., r.y + 9.)]);
        assert_eq!((d.page(0), d.contents.len()), (98, 1));
        assert!(!d.previewing());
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
                d.layout.cards[1].ink.len(),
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
        assert_eq!(d.contents.len(), 1);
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
        let state = |d: &Desk| {
            let x = d.layout.cards.first().map(|c| c.x);
            (d.page_ink(0), d.page_ink(1), d.layout.ink.len(), x)
        };
        let mut states = vec![state(&d)];
        for card in [0, 1, 0] {
            let line = [d.at(card, 0.2, 0.2), d.at(card, 0.4, 0.3)];
            d.stroke(Tool::Note, &line);
            states.push(state(&d));
        }
        d.stroke(Tool::Note, &[(5., 5.), (9., 9.)]);
        states.push(state(&d));
        let strip = d.strip(0).0;
        let grip = (strip.x + 9., strip.y + 9.);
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
        d.turn_to(0, 4);
        d.read_page(0);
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
        let exported = d.contents.len() - 1;
        d.turn_to(exported, 4);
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
        assert!(matches!(d.contents[0].kind, Kind::Missing(_)));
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
        assert_eq!((d.contents.len(), d.layout.ink.len()), (1, 1));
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
        let layout: Layout = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string_pretty(&layout).unwrap(), old);
        fs::write(v.root.join("Desks/古い机.json"), old).unwrap();
        let mut d = v.open("Desks/古い机.json");
        assert_eq!((d.page(0), d.message.as_str()), (10, ""));
        d.click(0, Action::Next);
        d.save().unwrap();
        drop(d);
        assert_eq!(v.open("Desks/古い机.json").page(0), 11);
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
