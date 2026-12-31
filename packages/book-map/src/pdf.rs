use crate::annotations::{self, Annotation, Id};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString, c_char, c_void},
    path::Path,
    sync::Arc,
    sync::mpsc,
    thread,
};
unsafe extern "C" {
    fn book_open(path: *const c_char, count: *mut i32) -> *mut c_void;
    fn book_close(book: *mut c_void);
    fn book_load(
        book: *mut c_void,
        page: i32,
        state: *mut c_void,
        visit: unsafe extern "C" fn(*mut c_void, *const c_char, i32, f32, f32, f32, f32) -> i32,
        point: unsafe extern "C" fn(*mut c_void, i32, f32, f32),
    ) -> i32;
    fn book_fingerprint(
        book: *mut c_void,
        page: i32,
        hash: *mut u8,
        blank: *mut i32,
        bounds: *mut f32,
    ) -> i32;
    fn book_inks(
        book: *mut c_void,
        page: i32,
        state: *mut c_void,
        found: unsafe extern "C" fn(*mut c_void, *const c_char),
    ) -> i32;
    fn book_sync_state(
        book: *mut c_void,
        state: *mut c_void,
        found: unsafe extern "C" fn(*mut c_void, *const c_char),
    ) -> i32;
    fn book_render(book: *mut c_void, x: i32, y: i32, w: i32, h: i32, s: f32, buf: *mut u8) -> i32;
}
type Texts = Vec<String>;
unsafe extern "C" fn collect(state: *mut c_void, text: *const c_char) {
    let texts = unsafe { &mut *state.cast::<Texts>() };
    texts.push(unsafe { CStr::from_ptr(text) }.to_string_lossy().into());
}

pub struct Book {
    ptr: *mut c_void,
    pub pages: i32,
}
impl Drop for Book {
    fn drop(&mut self) {
        unsafe { book_close(self.ptr) }
    }
}
impl Book {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
        let mut pages = 0;
        let ptr = unsafe { book_open(file.as_ptr(), &mut pages) };
        if ptr.is_null() {
            return Err("PDFを開けませんでした。".into());
        }
        Ok(Self { ptr, pages })
    }
    /// What a page looks like without its annotations, whether it is blank, and its bounds.
    pub fn fingerprint(&self, page: i32) -> Result<([u8; 32], bool, [f32; 4]), String> {
        let (mut hash, mut blank, mut bounds) = ([0; 32], 0, [0.; 4]);
        match unsafe {
            book_fingerprint(
                self.ptr,
                page,
                hash.as_mut_ptr(),
                &mut blank,
                bounds.as_mut_ptr(),
            )
        } {
            0 => Err(format!("{}ページ目を読み取れませんでした。", page + 1)),
            _ => Ok((hash, blank != 0, bounds)),
        }
    }
    /// The handwriting that the PDF itself has on a page.
    pub fn inks(&self, page: i32) -> Result<Vec<String>, String> {
        let mut texts = Texts::new();
        let state = (&raw mut texts).cast();
        match unsafe { book_inks(self.ptr, page, state, collect) } {
            0 => Err(format!(
                "{}ページ目の注釈を読み取れませんでした。",
                page + 1
            )),
            _ => Ok(texts),
        }
    }
    /// The JSON that quaderno-sync keeps in the PDF.
    pub fn sync_state(&self) -> Result<Option<String>, String> {
        let mut texts = Texts::new();
        match unsafe { book_sync_state(self.ptr, (&raw mut texts).cast(), collect) } {
            0 => Err("PDFの同期情報を読み取れませんでした。".into()),
            _ => Ok(texts.pop()),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct Tile {
    pub page: i32,
    pub revision: u64,
    pub level: i32,
    pub x: i32,
    pub y: i32,
}
impl Tile {
    pub fn scale(self) -> f32 {
        2f32.powi(self.level)
    }
    pub fn size(self) -> (i32, i32) {
        let s = self.scale();
        (
            (612. * s).ceil() as i32 - self.x,
            (792. * s).ceil() as i32 - self.y,
        )
    }
}
pub struct Batch {
    pub tiles: Vec<Tile>,
    pub hidden: Arc<HashSet<Id>>,
}
pub struct Rendered {
    pub tile: Tile,
    pub data: Vec<u8>,
    pub annotations: Option<Vec<Annotation>>,
}
pub struct Renderer {
    pub annotations: HashMap<i32, Vec<Annotation>>,
    pub hidden: Arc<HashSet<Id>>,
    pub pages: i32,
    pub jobs: mpsc::Sender<Batch>,
    pub results: mpsc::Receiver<Rendered>,
}
impl Renderer {
    pub fn open(path: &Path) -> Result<Self, String> {
        let path = path.to_owned();
        let (jobs, requests) = mpsc::channel::<Batch>();
        let (send, results) = mpsc::sync_channel(12);
        let (ready, rx) = mpsc::channel();
        thread::spawn(move || {
            let Ok(book) = Book::open(&path) else { return };
            if ready.send(book.pages).is_err() {
                return;
            }
            let mut loaded = None;
            let mut queue = Batch {
                tiles: vec![],
                hidden: Arc::default(),
            };
            loop {
                if queue.tiles.is_empty() {
                    let Ok(batch) = requests.recv() else { return };
                    queue = batch;
                }
                for batch in requests.try_iter() {
                    queue = batch;
                }
                let Some(tile) = queue.tiles.pop() else {
                    continue;
                };
                let key = (tile.page, tile.revision);
                let mut annotations = None;
                if loaded != Some(key) {
                    loaded = None;
                    let mut index = annotations::Index {
                        page: tile.page,
                        hidden: &queue.hidden,
                        items: vec![],
                        counts: HashMap::new(),
                    };
                    if unsafe {
                        book_load(
                            book.ptr,
                            tile.page,
                            (&mut index as *mut annotations::Index).cast(),
                            annotations::visit,
                            annotations::point,
                        )
                    } == 0
                    {
                        if send
                            .send(Rendered {
                                tile,
                                data: vec![],
                                annotations: None,
                            })
                            .is_err()
                        {
                            return;
                        }
                        continue;
                    }
                    loaded = Some(key);
                    annotations = Some(index.items);
                }
                let (w, h) = tile.size();
                let (w, h) = (w.min(512), h.min(512));
                let mut pixels = vec![255; (w * h * 3) as usize];
                let ok = unsafe {
                    book_render(
                        book.ptr,
                        tile.x,
                        tile.y,
                        w,
                        h,
                        tile.scale(),
                        pixels.as_mut_ptr(),
                    )
                };
                if ok == 0 {
                    pixels.clear();
                }
                if send
                    .send(Rendered {
                        tile,
                        data: pixels,
                        annotations,
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let pages = rx.recv().map_err(|_| "PDFを開けませんでした".to_string())?;
        Ok(Self {
            annotations: HashMap::new(),
            hidden: Arc::default(),
            pages,
            jobs,
            results,
        })
    }
}

#[repr(C)]
struct Point {
    x: f32,
    y: f32,
}
unsafe extern "C" {
    fn book_add_ink(
        book: *mut c_void,
        index: i32,
        nm: *const c_char,
        custom: *const c_char,
        points: *const Point,
        count: i32,
    ) -> i32;
    fn book_save(book: *mut c_void, path: *const c_char) -> i32;
}

pub fn export(
    source: &Path,
    dest: &Path,
    strokes: &[(i32, crate::ink::Stroke)],
    custom: Option<CString>,
) -> Result<(), String> {
    if dest.exists() {
        return Err("同名のファイルがあります。別の名前を指定してください。".into());
    }
    let book = Book::open(source)?;
    for (page, stroke) in strokes {
        let Some(t) = &stroke.pdf else { continue };
        let nm = CString::new(t.id.as_str()).map_err(|e| e.to_string())?;
        let [x0, y0, _, _] = t.bounds;
        let (area, scale) = t.frame();
        let mut points: Vec<_> = stroke
            .points
            .iter()
            .map(|&(x, y, _)| Point {
                x: x0 + ((x - area.x) / scale) as f32,
                y: y0 + ((y - area.y) / scale) as f32,
            })
            .collect();
        if points.len() == 1 {
            points.push(Point {
                x: points[0].x + 0.01,
                y: points[0].y,
            });
        }
        let n = i32::try_from(points.len()).map_err(|e| e.to_string())?;
        if n == 0
            || unsafe {
                book_add_ink(
                    book.ptr,
                    *page,
                    nm.as_ptr(),
                    custom.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                    points.as_ptr(),
                    n,
                )
            } == 0
        {
            return Err(format!(
                "{}ページ目に注釈を追加できませんでした。",
                page + 1
            ));
        }
    }
    let tmp = tempfile::NamedTempFile::new_in(dest.parent().unwrap_or(Path::new(".")))
        .map_err(|e| e.to_string())?;
    let out = CString::new(tmp.path().as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    if unsafe { book_save(book.ptr, out.as_ptr()) } == 0 {
        return Err("PDFを保存できませんでした。暗号化されたPDFには対応していません。".into());
    }
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    tmp.persist_noclobber(dest).map_err(|e| e.to_string())?;
    Ok(())
}
