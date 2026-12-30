use crate::{
    map::{CELL_H, MARGIN, Map, PAGE_W, View},
    pdf::Renderer,
};
use gtk::{gdk, gio, glib, graphene, gsk, pango, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    fs,
    io::Write,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};

const WIDTH: f64 = 600.;
const HEIGHT: f64 = 770.;
const GAP: f64 = 28.;
/// A desk file with this ending belongs to the folder it is in. Every other desk file
/// holds Library files only, in the format that older versions read.
const FOLDER_DESK: &str = ".bookmap.json";

/// Where a desk looks for its files. All paths are canonical.
#[derive(Clone)]
struct Place {
    root: PathBuf,
    library: PathBuf,
    folder: Option<PathBuf>,
}
impl Place {
    /// Returns the desk at `path` with the path of its file.
    fn open(root: &Path, path: &Path) -> Result<(Self, PathBuf), String> {
        let library = library(root);
        if let Some(file) = folder_desk(path) {
            let root = root.canonicalize().map_err(|e| e.to_string())?;
            let file = std::path::absolute(file).map_err(|e| e.to_string())?;
            let folder = file.parent().unwrap().canonicalize();
            let folder = folder.map_err(|e| e.to_string())?;
            if folder == root || !folder.strip_prefix(&root).is_ok_and(visible) {
                return Err(format!(
                    "{} の中のフォルダを指定してください。隠しフォルダは使えません",
                    root.display()
                ));
            }
            let file = folder.join(file.file_name().unwrap());
            if file.is_symlink() {
                return Err("机の配置ファイルがシンボリックリンクです".into());
            }
            let place = Self {
                root,
                library,
                folder: Some(folder),
            };
            return Ok((place, file));
        }
        fs::create_dir_all(root.join("Desks")).map_err(|e| e.to_string())?;
        let library = library.canonicalize().map_err(|e| e.to_string())?;
        let place = Self {
            root: root.canonicalize().map_err(|e| e.to_string())?,
            library,
            folder: None,
        };
        Ok((place, path.into()))
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Base {
    Desk,
    Root,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Source {
    /// What `relative` starts from. None is the Library, and only then `id` has a meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<Base>,
    id: Option<String>,
    relative: PathBuf,
}
#[derive(Deserialize)]
struct Book {
    id: String,
    pdf: String,
}

fn marker(dir: &Path) -> Option<Book> {
    serde_json::from_slice(&fs::read(dir.join(".reading.json")).ok()?).ok()
}
fn within(path: &Path) -> bool {
    path.components()
        .all(|p| matches!(p, std::path::Component::Normal(_)))
}
/// Hidden names in the Vault are the data of Git, Obsidian and the sync tools.
fn visible(path: &Path) -> bool {
    within(path)
        && path
            .iter()
            .all(|name| !name.as_encoded_bytes().starts_with(b"."))
}
impl Source {
    fn new(place: &Place, path: &Path) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let Some(folder) = &place.folder else {
            return Self::in_library(&place.library, &path);
        };
        let shared = path
            .strip_prefix(&place.root)
            .map_err(|_| "Vault 内の資料を選んでください")?;
        if !visible(shared) {
            return Err("隠しファイルと隠しフォルダの中の資料は置けません".into());
        }
        if !path.is_file() {
            return Err("ファイルを選んでください".into());
        }
        let (base, relative) = match path.strip_prefix(folder) {
            Ok(local) => (Base::Desk, local),
            Err(_) => (Base::Root, shared),
        };
        Ok(Self {
            base: Some(base),
            id: None,
            relative: relative.into(),
        })
    }
    fn in_library(lib: &Path, path: &Path) -> Result<Self, String> {
        let rel = path
            .strip_prefix(lib)
            .map_err(|_| "Library 内の資料を選んでください")?;
        if !path.is_file() {
            return Err("ファイルを選んでください".into());
        }
        let first = rel.iter().next().unwrap();
        let folder = lib.join(first);
        if let Some(book) = marker(&folder) {
            let mut relative = rel.strip_prefix(first).unwrap().to_owned();
            if relative == Path::new(&book.pdf) {
                relative.clear()
            }
            return Ok(Self {
                base: None,
                id: Some(book.id),
                relative,
            });
        }
        Ok(Self {
            base: None,
            id: None,
            relative: rel.into(),
        })
    }
    fn resolve(&self, place: &Place) -> Option<PathBuf> {
        let dir = match self.base {
            None => {
                let path = self.resolve_in_library(&place.library)?;
                if place.folder.is_some() && !path.strip_prefix(&place.root).is_ok_and(visible) {
                    return None;
                }
                return Some(path);
            }
            Some(Base::Desk) => place.folder.as_ref()?,
            Some(Base::Root) => &place.root,
        };
        if !visible(&self.relative) {
            return None;
        }
        // Symbolic links may lead to another place in the Vault, but not out of it.
        let path = dir.join(&self.relative).canonicalize().ok()?;
        (path.strip_prefix(&place.root).is_ok_and(visible) && path.is_file()).then_some(path)
    }
    fn resolve_in_library(&self, lib: &Path) -> Option<PathBuf> {
        let path = if let Some(id) = &self.id {
            fs::read_dir(lib).ok()?.flatten().find_map(|f| {
                let b = marker(&f.path())?;
                if &b.id != id {
                    return None;
                }
                let rel = if self.relative.as_os_str().is_empty() {
                    Path::new(&b.pdf)
                } else {
                    &self.relative
                };
                within(rel).then(|| f.path().join(rel))
            })?
        } else {
            if !within(&self.relative) {
                return None;
            }
            lib.join(&self.relative)
        };
        path.canonicalize()
            .ok()
            .filter(|p| p.starts_with(lib) && p.is_file())
    }
}
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

fn library(root: &Path) -> PathBuf {
    let library = root.join("Library");
    library.canonicalize().unwrap_or(library)
}
/// Takes the desk out of `args`, if they start with one. The rest are files to add.
fn take_desk(root: &Path, args: &mut Vec<PathBuf>) -> Option<PathBuf> {
    let first = args.first()?;
    (folder_desk(first).is_some() || is_desk(&library(root), first)).then(|| args.remove(0))
}
/// The desk file, if `path` is a folder or the desk file of one.
fn folder_desk(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Some(path.join(FOLDER_DESK));
    }
    let name = path.file_name()?.to_str()?;
    name.ends_with(FOLDER_DESK).then(|| path.into())
}
/// A new name beside `file` that opens as the same kind of desk.
fn copy_of(file: &Path) -> PathBuf {
    let ending = folder_desk(file).map_or(".json", |_| FOLDER_DESK);
    file.with_file_name(format!("別の配置-{}{ending}", glib::uuid_string_random()))
}
fn is_desk(lib: &Path, path: &Path) -> bool {
    // A new desk does not exist yet, so only its folder can be resolved.
    let folder = std::path::absolute(path)
        .ok()
        .and_then(|p| p.parent()?.canonicalize().ok());
    ext(path) == "json" && !folder.is_some_and(|f| f.starts_with(lib))
}

enum Content {
    Pdf(Map),
    Image(gdk::Texture),
    Text(pango::Layout),
}
impl Content {
    fn open(path: &Path, context: &pango::Context) -> Result<Self, &'static str> {
        if ext(path) == "pdf" {
            let mut map = Map::new(Renderer::open(path).map_err(|_| "PDFを開けませんでした")?);
            map.cols = 1;
            return Ok(Self::Pdf(map));
        }
        let bytes = fs::read(path).map_err(|_| "資料を読み込めませんでした")?;
        let bytes = glib::Bytes::from_owned(bytes);
        if let Ok(image) = gdk::Texture::from_bytes(&bytes) {
            return Ok(Self::Image(image));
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
        Ok(Self::Text(layout))
    }
}
fn paper(w: f32, h: f32) -> gtk::Snapshot {
    let s = gtk::Snapshot::new();
    s.append_color(
        &gdk::RGBA::new(1., 0.995, 0.975, 1.),
        &graphene::Rect::new(0., 0., w, h),
    );
    s
}
fn contain(w: f32, h: f32, image_w: f32, image_h: f32) -> graphene::Rect {
    let scale = (w / image_w).min(h / image_h);
    let (image_w, image_h) = (image_w * scale, image_h * scale);
    graphene::Rect::new((w - image_w) / 2., (h - image_h) / 2., image_w, image_h)
}

#[derive(Serialize, Deserialize, Clone)]
struct Card {
    source: Source,
    x: f64,
    y: f64,
    scroll: f64,
}
#[derive(Serialize, Deserialize, Clone)]
struct Layout {
    cards: Vec<Card>,
    cx: f64,
    cy: f64,
    zoom: f64,
    #[serde(default = "default_height")]
    height: f64,
}

fn default_height() -> f64 {
    HEIGHT
}

struct Desk {
    place: Place,
    file: RefCell<PathBuf>,
    base: RefCell<Option<Vec<u8>>>,
    layout: RefCell<Layout>,
    fixed: gtk::Fixed,
    // The viewport. `fixed` cannot give its size: GTK enlarges it to hold every card.
    canvas: gtk::DrawingArea,
    changed: Cell<bool>,
    notice: gtk::Label,
}
type Shared = Rc<Desk>;
impl Desk {
    fn save(&self) -> Result<(), String> {
        if !self.changed.get() {
            return Ok(());
        }
        let mut file = self.file.borrow_mut();
        let bytes = serde_json::to_vec_pretty(&*self.layout.borrow()).map_err(|e| e.to_string())?;
        let mut tmp =
            tempfile::NamedTempFile::new_in(file.parent().unwrap()).map_err(|e| e.to_string())?;
        tmp.write_all(&bytes)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        let disk = match fs::read(&*file) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.to_string()),
        };
        if disk != *self.base.borrow() {
            let copy = copy_of(&file);
            tmp.persist_noclobber(&copy).map_err(|e| e.to_string())?;
            *file = copy;
            self.message("別の端末で配置が変わったため、今の配置は別の机に保存しました");
        } else {
            tmp.persist(&*file).map_err(|e| e.to_string())?;
        }
        self.base.replace(Some(bytes));
        self.changed.set(false);
        Ok(())
    }
    fn message(&self, text: &str) {
        self.notice.set_text(text);
        self.notice.set_visible(!text.is_empty());
    }
    fn edit(&self, f: impl FnOnce(&mut Layout)) {
        f(&mut self.layout.borrow_mut());
        self.changed.set(true)
    }
    fn fit(&self) {
        self.edit(|l| {
            if l.cards.is_empty() {
                return;
            }
            let bounds = |coord: fn(&Card) -> f64, size: f64| {
                let min = l.cards.iter().map(coord).fold(f64::INFINITY, f64::min);
                let max = l.cards.iter().map(coord).fold(f64::NEG_INFINITY, f64::max) + size;
                ((min + max) / 2., max - min)
            };
            let (x, w) = bounds(|c| c.x, WIDTH);
            let by_width = ((self.canvas.width() as f64 - 50.) / w).clamp(0.18, 2.);
            let available = self.canvas.height() as f64 - 104.;
            if l.cards.iter().all(|card| card.y == l.cards[0].y) {
                l.height = (available / by_width).clamp(HEIGHT, 1400.);
            }
            let (y, h) = bounds(|c| c.y, l.height);
            l.cx = x;
            l.cy = y + 16. / by_width;
            l.zoom = ((self.canvas.width() as f64 - 50.) / w)
                .min((self.canvas.height() as f64 - 100.) / h)
                .clamp(0.18, 2.);
        })
    }
    fn add(self: &Shared, path: PathBuf, at: Option<(f64, f64)>) {
        let source = match Source::new(&self.place, &path) {
            Ok(s) => s,
            Err(e) => {
                self.message(&e);
                return;
            }
        };
        self.message("");
        // A Library file can be on the desk with either base.
        let path = source.resolve(&self.place);
        self.edit(|l| {
            let mut cards = l.cards.iter();
            if let Some(c) = cards.find(|c| c.source.resolve(&self.place) == path) {
                l.cx = c.x + WIDTH / 2.;
                l.cy = c.y + l.height / 2.;
                return;
            }
            let (x, y) = at.unwrap_or_else(|| {
                (
                    l.cards.iter().map(|c| c.x + WIDTH + GAP).fold(0., f64::max),
                    0.,
                )
            });
            l.cards.push(Card {
                source,
                x,
                y,
                scroll: 0.,
            });
        });
        self.rebuild();
        if at.is_none() && self.canvas.width() > 0 {
            self.fit()
        }
    }
    fn rebuild(self: &Shared) {
        while let Some(child) = self.fixed.first_child() {
            self.fixed.remove(&child)
        }
        for (i, c) in self.layout.borrow().cards.iter().enumerate() {
            self.mount(i, c);
        }
    }
    fn mount(self: &Shared, i: usize, c: &Card) {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let title = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.)
            .ellipsize(pango::EllipsizeMode::Middle)
            .css_classes(["doc-title"])
            .build();
        title.set_cursor_from_name(Some("grab"));
        let pages = gtk::Label::builder().css_classes(["doc-pages"]).build();
        let close = button("window-close-symbolic", "机から外す");
        strip.append(&title);
        strip.append(&pages);
        strip.append(&close);
        panel.append(&strip);
        let body = gtk::Overlay::new();
        body.set_vexpand(true);
        body.set_overflow(gtk::Overflow::Hidden);
        let pic = gtk::Picture::new();
        pic.set_can_shrink(true);
        pic.set_content_fit(gtk::ContentFit::Fill);
        body.set_child(Some(&pic));
        panel.append(&body);
        self.fixed.put(&panel, 0., 0.);
        let weak = Rc::downgrade(self);
        close.connect_clicked(move |_| {
            if let Some(d) = weak.upgrade() {
                d.edit(|l| {
                    l.cards.remove(i);
                });
                d.rebuild();
            }
        });
        drag(&title, self, Some(i));
        let path = c.source.resolve(&self.place);
        if let Some(p) = &path {
            title.set_text(&if c.source.relative.as_os_str().is_empty() {
                p.parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            } else {
                crate::doc_title_from_path(p)
            });
            title.set_tooltip_text(Some(&p.to_string_lossy()));
        }
        let content = path
            .as_ref()
            .ok_or("資料が見つかりません")
            .and_then(|p| Content::open(p, &pic.pango_context()));
        if let Err(error) = &content {
            body.add_overlay(&gtk::Label::new(Some(error)));
            title.set_text(&c.source.relative.to_string_lossy());
        }
        let limit = Rc::new(Cell::new(0.0_f64));
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(self);
        let max = limit.clone();
        scroll.connect_scroll(move |ev, _, dy| {
            if ev
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }
            if let Some(d) = weak.upgrade() {
                d.edit(|l| {
                    let card = &mut l.cards[i];
                    card.scroll = (card.scroll + dy * 74. / l.zoom).clamp(0., max.get());
                })
            }
            glib::Propagation::Stop
        });
        body.add_controller(scroll);
        let weak = Rc::downgrade(self);
        let stamp = path.as_ref().and_then(|p| modified(p));
        let last = Cell::new((0, 0, -1.0));
        let content = RefCell::new(content);
        let next = Cell::new(std::time::Instant::now() + std::time::Duration::from_secs(3));
        panel.add_tick_callback(move |panel, _| {
            let Some(d) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let l = d.layout.borrow();
            let Some(c) = l.cards.get(i) else {
                return glib::ControlFlow::Break;
            };
            if std::time::Instant::now() >= next.get() {
                next.set(std::time::Instant::now() + std::time::Duration::from_secs(3));
                if path.as_ref().and_then(|p| modified(p)) != stamp
                    || (path.is_none() && c.source.resolve(&d.place).is_some())
                {
                    let weak = weak.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(d) = weak.upgrade() {
                            d.rebuild()
                        }
                    });
                    return glib::ControlFlow::Break;
                }
            }
            let z = l.zoom;
            let x = (c.x - l.cx) * z + d.canvas.width() as f64 / 2.;
            let y = (c.y - l.cy) * z + d.canvas.height() as f64 / 2.;
            let size = ((WIDTH * z) as i32, (l.height * z) as i32);
            if panel.size_request() != size {
                panel.set_size_request(size.0, size.1)
            }
            if d.fixed.child_position(panel) != (x.round(), y.round()) {
                d.fixed.move_(panel, x.round(), y.round())
            }
            let (w, h) = (pic.width(), pic.height());
            if w < 1
                || h < 1
                || x + (w as f64) < 0.
                || y + (size.1 as f64) < 0.
                || x > d.canvas.width() as f64
                || y > d.canvas.height() as f64
            {
                return glib::ControlFlow::Continue;
            }
            let z = w as f64 / WIDTH;
            let changed = last.replace((w, h, c.scroll)) != (w, h, c.scroll);
            match content.borrow_mut().as_mut() {
                Ok(Content::Pdf(m)) => {
                    let scale = w as f64 / PAGE_W;
                    limit.set(((m.content_size().1 - 2. * MARGIN) * scale - h as f64).max(0.) / z);
                    m.update(&pic);
                    if changed {
                        let offset = c.scroll.min(limit.get()) * z;
                        m.view = View {
                            x: -MARGIN * scale,
                            y: -MARGIN * scale - offset,
                            z: scale,
                        };
                        m.dirty = true;
                        pages.set_text(&format!(
                            "{} / {}",
                            ((offset + h as f64 / 2.) / (CELL_H * scale)).floor() as i32 + 1,
                            m.pdf.pages
                        ));
                        m.update(&pic);
                    }
                }
                Ok(Content::Image(image)) if changed => {
                    let (w, h) = (w as f32, h as f32);
                    let s = paper(w, h);
                    s.append_scaled_texture(
                        image,
                        gsk::ScalingFilter::Trilinear,
                        &contain(w, h, image.width() as f32, image.height() as f32),
                    );
                    pic.set_paintable(s.to_paintable(Some(&graphene::Size::new(w, h))).as_ref());
                }
                Ok(Content::Text(layout)) if changed => {
                    limit.set((layout.pixel_size().1 as f64 + 70. - h as f64 / z).max(0.));
                    let (w, h) = (w as f32, h as f32);
                    let s = paper(w, h);
                    s.scale(z as f32, z as f32);
                    s.translate(&graphene::Point::new(
                        35.,
                        35. - c.scroll.min(limit.get()) as f32,
                    ));
                    s.append_layout(layout, &gdk::RGBA::new(0.13, 0.16, 0.19, 1.));
                    pic.set_paintable(s.to_paintable(Some(&graphene::Size::new(w, h))).as_ref());
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        });
    }
}
fn modified(p: &Path) -> Option<(SystemTime, u64)> {
    let m = p.metadata().ok()?;
    Some((m.modified().ok()?, m.len()))
}
fn button(name: &str, tip: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(name)
        .tooltip_text(tip)
        .css_classes(["flat", "hud-btn"])
        .build()
}
fn drag(widget: &impl IsA<gtk::Widget>, desk: &Shared, index: Option<usize>) {
    let g = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0., 0.)));
    let saved = start.clone();
    let origin = Rc::new(Cell::new(None));
    let begin = origin.clone();
    let weak = Rc::downgrade(desk);
    g.connect_drag_begin(move |gesture, _, _| {
        begin.set(gesture.current_event().and_then(|e| e.position()));
        if index.is_some() {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
        if let Some(d) = weak.upgrade() {
            let l = d.layout.borrow();
            saved.set(match index {
                Some(i) => (l.cards[i].x, l.cards[i].y),
                None => (l.cx, l.cy),
            });
        }
    });
    let weak = Rc::downgrade(desk);
    g.connect_drag_update(move |gesture, dx, dy| {
        let (dx, dy) = match (
            origin.get(),
            gesture.current_event().and_then(|e| e.position()),
        ) {
            (Some((a, b)), Some((x, y))) => (x - a, y - b),
            _ => (dx, dy),
        };
        if let Some(d) = weak.upgrade() {
            d.edit(|l| {
                let (x, y) = start.get();
                if let Some(i) = index {
                    l.cards[i].x = x + dx / l.zoom;
                    l.cards[i].y = y + dy / l.zoom
                } else {
                    l.cx = x - dx / l.zoom;
                    l.cy = y - dy / l.zoom
                }
            })
        }
    });
    widget.add_controller(g);
}
/// A desk as it was read from the disk.
struct Opened {
    place: Place,
    file: PathBuf,
    base: Option<Vec<u8>>,
    layout: Layout,
}
impl Opened {
    fn read(root: &Path, desk: &Path) -> Result<Self, String> {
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
            },
        };
        if !(0.18..=3.).contains(&layout.zoom) || !(HEIGHT..=1400.).contains(&layout.height) {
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
/// Asks for a folder until one opens as a desk. Returns None if the user cancels.
async fn choose(root: &Path) -> Result<Option<Opened>, glib::Error> {
    let chooser = gtk::FileDialog::builder()
        .title("机にするフォルダを選ぶ")
        .accept_label("開く")
        .initial_folder(&gio::File::for_path(root.join("Desks")))
        .build();
    loop {
        let folder = match chooser.select_folder_future(None::<&gtk::Window>).await {
            Ok(folder) => folder,
            Err(e) if e.matches(gtk::DialogError::Dismissed) => return Ok(None),
            Err(e) => return Err(e),
        };
        let opened = folder
            .path()
            .ok_or_else(|| "この PC のフォルダを選んでください".into())
            .and_then(|path| Opened::read(root, &path.join(FOLDER_DESK)));
        match opened {
            Ok(desk) => return Ok(Some(desk)),
            Err(error) => {
                let alert = gtk::AlertDialog::builder()
                    .message("机を開けませんでした")
                    .detail(error)
                    .buttons(["選び直す"])
                    .build();
                // Closing the message also leads back to the chooser.
                let _ = alert.choose_future(None::<&gtk::Window>).await;
            }
        }
    }
}
pub fn run(mut args: Vec<PathBuf>) -> Result<(), String> {
    let root = PathBuf::from(std::env::var_os("BOOK_MAP_ROOT").unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap())
            .join("Reading")
            .into()
    }));
    if args.first().is_some_and(|v| v == Path::new("--desk")) {
        args.remove(0);
    }
    let desk = take_desk(&root, &mut args)
        .map(|path| Opened::read(&root, &path))
        .transpose()?;
    let app = gtk::Application::builder()
        .application_id("local.bookmap.Desk")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let start = Cell::new(Some((desk, args)));
    let failure = Rc::new(RefCell::new(None));
    let failed = failure.clone();
    app.connect_activate(move |app| {
        let Some((desk, files)) = start.take() else {
            return;
        };
        if let Some(desk) = desk {
            return show(app, desk, &files);
        }
        let (app, root, failed) = (app.clone(), root.clone(), failed.clone());
        // Without a window or a hold, the application ends before the future starts.
        let hold = app.hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            match choose(&root).await {
                Ok(Some(desk)) => show(&app, desk, &files),
                Ok(None) => {}
                Err(e) => *failed.borrow_mut() = Some(e.to_string()),
            }
        });
    });
    app.run_with_args::<&str>(&[]);
    failure.take().map_or(Ok(()), Err)
}
fn show(app: &gtk::Application, desk: Opened, files: &[PathBuf]) {
    let Opened {
        place,
        file,
        base,
        layout,
    } = desk;
    crate::load_css();
    let name = place.folder.as_ref().and_then(|f| f.file_name());
    let name = name.map_or_else(
        || crate::doc_title_from_path(&file),
        |n| n.to_string_lossy().into_owned(),
    );
    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title(format!("{name} — Book Map"))
        .default_width(1360)
        .default_height(910)
        .css_classes(["book-map-window"])
        .build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.set_visible(false);
    win.set_titlebar(Some(&bar));
    let overlay = gtk::Overlay::new();
    win.set_child(Some(&overlay));
    let canvas = gtk::DrawingArea::new();
    overlay.set_child(Some(&canvas));
    let fixed = gtk::Fixed::new();
    fixed.set_overflow(gtk::Overflow::Hidden);
    overlay.add_overlay(&fixed);
    let notice = gtk::Label::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .margin_top(16)
        .css_classes(["floating-surface", "doc-pill", "doc-title"])
        .visible(false)
        .build();
    overlay.add_overlay(&notice);
    let d = Rc::new(Desk {
        place,
        file: RefCell::new(file),
        base: RefCell::new(base),
        layout: RefCell::new(layout),
        fixed,
        canvas,
        notice,
        changed: Cell::new(false),
    });
    d.rebuild();
    for path in files {
        d.add(path.clone(), None)
    }
    let dock = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(4)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(12)
        .css_classes(["floating-surface"])
        .build();
    let add = button("list-add-symbolic", "資料を並べる（Ctrl+O）");
    let fit = button("zoom-fit-best-symbolic", "机全体を表示（0）");
    let full = button("view-fullscreen-symbolic", "全画面（F11）");
    dock.append(&add);
    dock.append(&fit);
    dock.append(&full);
    overlay.add_overlay(&dock);
    let weak = win.downgrade();
    full.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            if w.is_fullscreen() {
                w.unfullscreen()
            } else {
                w.fullscreen()
            }
        }
    });
    let desk = d.clone();
    fit.connect_clicked(move |_| desk.fit());
    let desk = d.clone();
    let weak = win.downgrade();
    add.connect_clicked(move |_| {
        let desk = desk.clone();
        let chooser = gtk::FileDialog::builder()
            .title("資料を並べる")
            .initial_folder(&gio::File::for_path(
                desk.place.folder.as_ref().unwrap_or(&desk.place.library),
            ))
            .build();
        chooser.open_multiple(
            weak.upgrade().as_ref(),
            None::<&gio::Cancellable>,
            move |r| {
                if let Ok(list) = r {
                    for f in list.iter::<gio::File>().flatten() {
                        if let Some(path) = f.path() {
                            desk.add(path, None)
                        }
                    }
                }
            },
        );
    });
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, k, _, mods| {
        match k {
            gdk::Key::o if mods.contains(gdk::ModifierType::CONTROL_MASK) => add.emit_clicked(),
            gdk::Key::_0 => fit.emit_clicked(),
            gdk::Key::F11 => full.emit_clicked(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    drag(&d.fixed, &d, None);
    // Scroll events may omit the pointer position on X11.
    let pointer = Rc::new(Cell::new(None));
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pos = pointer.clone();
    motion.connect_enter(move |_, x, y| pos.set(Some((x, y))));
    let pos = pointer.clone();
    motion.connect_motion(move |_, x, y| pos.set(Some((x, y))));
    d.fixed.add_controller(motion);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let weak = Rc::downgrade(&d);
    wheel.connect_scroll(move |_, _, dy| {
        if let Some(d) = weak.upgrade() {
            let (x, y) = pointer
                .get()
                .unwrap_or_else(|| (d.canvas.width() as f64 / 2., d.canvas.height() as f64 / 2.));
            d.edit(|l| {
                let z = (l.zoom * (-dy * 0.115).exp()).clamp(0.18, 3.);
                l.cx += (x - d.canvas.width() as f64 / 2.) * (1. / l.zoom - 1. / z);
                l.cy += (y - d.canvas.height() as f64 / 2.) * (1. / l.zoom - 1. / z);
                l.zoom = z;
            })
        }
        glib::Propagation::Stop
    });
    d.fixed.add_controller(wheel);
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    let weak = Rc::downgrade(&d);
    drop.connect_drop(move |_, value, x, y| {
        let (Some(d), Ok(list)) = (weak.upgrade(), value.get::<gdk::FileList>()) else {
            return false;
        };
        let (mut u, v) = {
            let l = d.layout.borrow();
            (
                l.cx + (x - d.canvas.width() as f64 / 2.) / l.zoom - WIDTH / 2.,
                l.cy + (y - d.canvas.height() as f64 / 2.) / l.zoom - 35.,
            )
        };
        for f in list.files() {
            if let Some(path) = f.path() {
                d.add(path, Some((u, v)));
                u += WIDTH + GAP
            }
        }
        true
    });
    d.fixed.add_controller(drop);
    let weak = Rc::downgrade(&d);
    glib::timeout_add_local(std::time::Duration::from_millis(900), move || {
        let Some(d) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if let Err(e) = d.save() {
            d.message(&e)
        }
        glib::ControlFlow::Continue
    });
    if !files.is_empty() {
        let desk = d.clone();
        win.add_tick_callback(move |w, _| {
            if w.width() < 2 {
                return glib::ControlFlow::Continue;
            }
            desk.fit();
            glib::ControlFlow::Break
        });
    }
    win.connect_close_request(move |_| {
        if let Err(e) = d.save() {
            d.message(&e);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn library_desk(lib: &Path) -> Place {
        Place {
            root: lib.into(),
            library: lib.into(),
            folder: None,
        }
    }
    /// A Vault with one file of each kind that a desk can show.
    fn vault() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("Vault");
        for path in [
            "Library/本/本.pdf",
            "attachments/図.png",
            "Desks/卒論/訳.md",
            "Desks/卒論/図/a.png",
            "Desks/卒論/.envrc",
            ".obsidian/app.json",
            "../外/秘密.md",
        ] {
            let path = root.join(path);
            fs::create_dir_all(&root).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "test").unwrap();
        }
        (tmp, root)
    }
    fn open(root: &Path, desk: &str) -> Result<(Place, PathBuf), String> {
        Place::open(root, &root.join(desk))
    }
    fn json(source: &Source) -> serde_json::Value {
        serde_json::to_value(source).unwrap()
    }
    #[test]
    fn folder_desk_keeps_its_files_when_it_moves() {
        let (_tmp, root) = vault();
        let (place, file) = open(&root, "Desks/卒論").unwrap();
        assert_eq!(file, root.join("Desks/卒論/.bookmap.json"));
        let saved = [
            ("Desks/卒論/訳.md", "desk", "訳.md"),
            ("Desks/卒論/図/a.png", "desk", "図/a.png"),
            ("Library/本/本.pdf", "root", "Library/本/本.pdf"),
            ("attachments/図.png", "root", "attachments/図.png"),
        ]
        .map(|(path, base, relative)| {
            let saved = json(&Source::new(&place, &root.join(path)).unwrap());
            assert_eq!(saved["base"], base);
            assert_eq!(saved["relative"], relative);
            saved
        });
        fs::rename(root.join("Desks/卒論"), root.join("完成")).unwrap();
        let (place, _) = open(&root, "完成/.bookmap.json").unwrap();
        for (saved, path) in saved.into_iter().zip([
            "完成/訳.md",
            "完成/図/a.png",
            "Library/本/本.pdf",
            "attachments/図.png",
        ]) {
            let source: Source = serde_json::from_value(saved).unwrap();
            assert_eq!(source.resolve(&place), Some(root.join(path)));
        }
    }
    #[test]
    fn folder_desk_stays_in_the_visible_vault() {
        use std::os::unix::fs::symlink;
        let (_tmp, root) = vault();
        let (place, _) = open(&root, "Desks/卒論").unwrap();
        let desk = root.join("Desks/卒論");
        for (link, to) in [
            ("外.md", "../外/秘密.md"),
            ("隠し.json", ".obsidian/app.json"),
            ("本.pdf", "Library/本/本.pdf"),
        ] {
            symlink(root.join(to), desk.join(link)).unwrap();
        }
        symlink(root.join("../外"), root.join("外")).unwrap();
        for path in [
            "../外/秘密.md",
            "外/秘密.md",
            "Desks/卒論/外.md",
            "Desks/卒論/隠し.json",
            "Desks/卒論/.envrc",
            ".obsidian/app.json",
            "attachments",
        ] {
            assert!(Source::new(&place, &root.join(path)).is_err(), "{path}");
        }
        let resolve = |base: &str, relative: &str| {
            let source = serde_json::json!({ "base": base, "relative": relative });
            let source: Source = serde_json::from_value(source).unwrap();
            source.resolve(&place)
        };
        let hidden = root.join("Library/.hidden");
        fs::write(&hidden, "hidden").unwrap();
        let legacy: Source = serde_json::from_str(r#"{"relative":".hidden"}"#).unwrap();
        assert_eq!(legacy.resolve(&place), None);
        let outside = root.join("../外/秘密.md").canonicalize().unwrap();
        for (base, relative) in [
            ("desk", "../../attachments/図.png"),
            ("desk", "外.md"),
            ("desk", "隠し.json"),
            ("desk", ".envrc"),
            ("desk", ""),
            ("root", "../外/秘密.md"),
            ("root", "外/秘密.md"),
            ("root", "Desks/../.obsidian/app.json"),
            ("root", ".obsidian/app.json"),
            ("root", outside.to_str().unwrap()),
        ] {
            assert_eq!(resolve(base, relative), None, "{base} {relative}");
        }
        let book = root.join("Library/本/本.pdf");
        assert_eq!(resolve("desk", "本.pdf"), Some(book.clone()));
        let linked = Source::new(&place, &desk.join("本.pdf")).unwrap();
        assert_eq!(linked.resolve(&place), Some(book));

        for path in ["", "../外", "外", ".obsidian", "Desks/../../外"] {
            assert!(open(&root, path).is_err(), "{path}");
        }
        assert!(open(&root, "Library/本").is_ok());
        symlink(root.join("../外/秘密.md"), desk.join(".bookmap.json")).unwrap();
        assert!(open(&root, "Desks/卒論").is_err());
    }
    #[test]
    fn only_a_named_desk_opens_without_a_choice() {
        let (_tmp, root) = vault();
        fs::create_dir(root.join("Desks/机")).unwrap();
        for desk in ["Desks/机.json", "Desks/机/.bookmap.json"] {
            fs::write(root.join(desk), "{}").unwrap();
        }
        let book = "Library/本/本.pdf";
        for (args, desk, files) in [
            (vec![], None, vec![]),
            (vec![book], None, vec![book]),
            (
                vec!["Library/a.json", book],
                None,
                vec!["Library/a.json", book],
            ),
            (vec!["Desks/卒論", book], Some("Desks/卒論"), vec![book]),
            (
                vec!["Desks/机.json", book],
                Some("Desks/机.json"),
                vec![book],
            ),
            (vec!["Desks/新.json"], Some("Desks/新.json"), vec![]),
        ] {
            let paths = |v: &[&str]| v.iter().map(|p| root.join(p)).collect::<Vec<_>>();
            let mut rest = paths(&args);
            let taken = take_desk(&root, &mut rest);
            assert_eq!(taken, desk.map(|d| root.join(d)), "{args:?}");
            assert_eq!(rest, paths(&files), "{args:?}");
        }
    }
    #[test]
    fn library_desks_keep_their_format() {
        let (_tmp, root) = vault();
        let old = r#"{
  "cards": [
    {
      "source": {
        "id": null,
        "relative": "本/本.pdf"
      },
      "x": 0.0,
      "y": 0.0,
      "scroll": 12.5
    }
  ],
  "cx": 300.0,
  "cy": 385.0,
  "zoom": 1.0,
  "height": 770.0
}"#;
        let layout: Layout = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string_pretty(&layout).unwrap(), old);

        let book = root.join("Library/本/本.pdf");
        for desk in ["Desks/机.json", "Desks/別の机.json"] {
            let (place, path) = open(&root, desk).unwrap();
            assert_eq!(path, root.join(desk));
            assert_eq!(layout.cards[0].source.resolve(&place), Some(book.clone()));
            assert_eq!(Source::new(&place, &book).unwrap(), layout.cards[0].source);
            assert!(Source::new(&place, &root.join("attachments/図.png")).is_err());
        }
        // The same cards still open after the file is moved into a folder.
        let (place, _) = open(&root, "Desks/卒論").unwrap();
        assert_eq!(layout.cards[0].source.resolve(&place), Some(book));

        let unknown = r#"{"base":"cloud","relative":"本/本.pdf"}"#;
        assert!(serde_json::from_str::<Source>(unknown).is_err());
    }
    #[test]
    fn conflict_copy_opens_as_the_same_kind_of_desk() {
        let (_tmp, root) = vault();
        for (desk, folder) in [
            ("Desks/卒論", Some(root.join("Desks/卒論"))),
            ("Desks/机.json", None),
        ] {
            let (_, file) = open(&root, desk).unwrap();
            let copy = copy_of(&file);
            assert_ne!(copy, file);
            let (place, reopened) = open(&root, copy.to_str().unwrap()).unwrap();
            assert_eq!((place.folder, reopened), (folder, copy));
        }
    }
    #[test]
    fn reading_rename_and_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().canonicalize().unwrap();
        let place = library_desk(&lib);
        let folder = lib.join("A");
        fs::create_dir(&folder).unwrap();
        fs::write(
            folder.join(".reading.json"),
            r#"{"pdf":"A.pdf","id":"test"}"#,
        )
        .unwrap();
        for name in ["A.pdf", "日本語訳.md"] {
            fs::write(folder.join(name), "test").unwrap()
        }
        let sources =
            ["A.pdf", "日本語訳.md"].map(|name| Source::new(&place, &folder.join(name)).unwrap());
        let renamed = lib.join("B");
        fs::rename(folder, &renamed).unwrap();
        fs::rename(renamed.join("A.pdf"), renamed.join("B.pdf")).unwrap();
        fs::write(
            renamed.join(".reading.json"),
            r#"{"pdf":"B.pdf","id":"test"}"#,
        )
        .unwrap();
        assert_eq!(sources[0].resolve(&place), Some(renamed.join("B.pdf")));
        assert_eq!(
            sources[1].resolve(&place),
            Some(renamed.join("日本語訳.md"))
        );
        let outside = Source {
            base: None,
            id: None,
            relative: "../outside.md".into(),
        };
        assert_eq!(outside.resolve(&place), None);
    }
    #[test]
    fn library_files_open_by_content() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().canonicalize().unwrap();
        let place = library_desk(&lib);
        let open = |name: &str, bytes: &[u8]| {
            fs::write(lib.join(name), bytes).unwrap();
            let path = Source::new(&place, &lib.join(name))
                .unwrap()
                .resolve(&place);
            Content::open(&path.unwrap(), &pango::Context::new())
        };
        let pixels = glib::Bytes::from_static(&[255; 6]);
        let png = gdk::MemoryTexture::new(2, 1, gdk::MemoryFormat::R8g8b8, &pixels, 6)
            .save_to_png_bytes();
        for name in ["図.png", "拡張子なし", "図.txt"] {
            let Ok(Content::Image(image)) = open(name, &png) else {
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
            (".envrc", "use flake"),
            ("空", ""),
        ] {
            let Ok(Content::Text(layout)) = open(name, text.as_bytes()) else {
                panic!("{name}")
            };
            assert_eq!(layout.text(), text);
            assert!(layout.attributes().is_none());
        }
        for (name, bytes) in [
            ("壊れた.png", &png[..20]),
            ("data.bin", b"\xff\xfe\x80"),
            ("nul.txt", b"a\0b"),
            ("壊れた.pdf", b"text"),
        ] {
            assert!(open(name, bytes).is_err(), "{name}");
        }
        fs::create_dir(lib.join("folder")).unwrap();
        assert!(Source::new(&place, &lib.join("folder")).is_err());
    }
    #[test]
    fn json_is_a_desk_only_outside_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let lib = root.join("Library");
        for dir in ["Library/本", "Desks"] {
            fs::create_dir_all(root.join(dir)).unwrap()
        }
        for (path, desk) in [
            ("Desks/机.json", true),
            ("Library/../Desks/机.json", true),
            ("Library/a.json", false),
            ("Library/本/a.JSON", false),
            ("Desks/../Library/a.json", false),
            ("Desks/a.md", false),
        ] {
            assert_eq!(is_desk(&lib, &root.join(path)), desk, "{path}");
        }
    }
    #[test]
    fn images_fit_without_distortion() {
        let rect = graphene::Rect::new;
        assert_eq!(contain(100., 200., 50., 50.), rect(0., 50., 100., 100.));
        assert_eq!(contain(200., 100., 800., 800.), rect(50., 0., 100., 100.));
    }
}
