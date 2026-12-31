use crate::{
    annotations::Id,
    pdf::{Batch, Rendered, Renderer, Tile},
    view::{Rect, View},
};
use gtk::{gdk, glib, prelude::*};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// The canvas that lines, annotations and tiles count on. A page of any size is fitted into its
/// middle, because saved handwriting and the saved IDs of hidden annotations contain these
/// coordinates. The desk shows only the part of the canvas that the page covers.
pub const PAGE_W: f64 = 612.0;
pub const PAGE_H: f64 = 792.0;

/// Where a page with these bounds lies on the canvas, and its scale there.
pub fn on_canvas(bounds: [f32; 4]) -> (Rect, f64) {
    let [x0, y0, x1, y1] = bounds.map(f64::from);
    let scale = (PAGE_W / (x1 - x0)).min(PAGE_H / (y1 - y0));
    let (w, h) = ((x1 - x0) * scale, (y1 - y0) * scale);
    let page = Rect::new((PAGE_W - w) / 2., (PAGE_H - h) / 2., w, h);
    (page, scale)
}

/// Draws the pages of one PDF. Every card of the PDF shares its tiles.
pub struct Pages {
    pub pdf: Renderer,
    textures: HashMap<Tile, (gdk::MemoryTexture, u64)>,
    failed: HashSet<Tile>,
    epoch: u64,
    revisions: HashMap<i32, u64>,
    queue: Vec<(f32, Tile)>,
}

impl Pages {
    pub fn new(pdf: Renderer) -> Self {
        Self {
            pdf,
            textures: HashMap::new(),
            failed: HashSet::new(),
            epoch: 0,
            revisions: HashMap::new(),
            queue: vec![],
        }
    }

    pub fn set_hidden(&mut self, hidden: &HashSet<Id>) {
        if self.pdf.hidden.as_ref() == hidden {
            return;
        }
        let pages: HashSet<_> = self
            .pdf
            .hidden
            .symmetric_difference(hidden)
            .map(|id| id.page)
            .collect();
        for page in &pages {
            *self.revisions.entry(*page).or_default() += 1;
            self.pdf.annotations.remove(page);
        }
        self.textures.retain(|k, _| !pages.contains(&k.page));
        self.failed.retain(|k| !pages.contains(&k.page));
        self.pdf.hidden = Arc::new(hidden.clone());
    }

    /// Takes finished tiles from the renderer. Returns true if there were any.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for Rendered {
            tile: k,
            data,
            annotations,
        } in self.pdf.results.try_iter().take(20)
        {
            if k.revision != self.revisions.get(&k.page).copied().unwrap_or(0) {
                continue;
            }
            if let Some(items) = annotations {
                self.pdf.annotations.insert(k.page, items);
            }
            changed = true;
            if data.is_empty() {
                self.failed.insert(k);
                continue;
            }
            let (w, h) = k.size();
            let w = w.min(512);
            let tex = gdk::MemoryTexture::new(
                w,
                h.min(512),
                gdk::MemoryFormat::R8g8b8,
                &glib::Bytes::from_owned(data),
                w as usize * 3,
            );
            self.textures.insert(k, (tex, self.epoch));
        }
        changed
    }

    pub fn failed(&self, page: i32) -> bool {
        self.failed.iter().any(|k| k.page == page)
    }

    pub fn begin(&mut self) {
        self.epoch += 1;
        self.queue.clear();
    }

    /// Draws one page into `area` and notes which tiles are still missing. `frame` maps the
    /// canvas to the screen. `depth` counts the sheets in front of the page. Below the first
    /// one, a rough page is enough.
    pub fn draw(
        &mut self,
        snap: &gtk::Snapshot,
        page: i32,
        frame: View,
        area: Rect,
        window: (f64, f64),
        depth: i32,
        scale: i32,
    ) {
        let Some(seen) = area.overlap(Rect::new(0., 0., window.0, window.1)) else {
            return;
        };
        let (left, top) = frame.world(seen.x, seen.y);
        let (right, bottom) = frame.world(seen.right(), seen.bottom());
        let (x, y, z) = (frame.x as f32, frame.y as f32, frame.z as f32);
        let (w, h) = (window.0 as f32, window.1 as f32);
        let level = match depth {
            0 | 1 => (z * scale as f32).log2().ceil().clamp(-3., 4.) as i32,
            _ => -3,
        };
        snap.push_clip(&area.into());
        for l in -3..=level {
            let s = 2f32.powi(l);
            let step = 512. * z / s;
            let tiles = |from: f64, to: f64| {
                let n = s as f64 / 512.;
                ((from * n).floor() as i32).max(0)..(to * n).ceil() as i32
            };
            for i in tiles(left, right) {
                for j in tiles(top, bottom) {
                    let k = Tile {
                        revision: self.revisions.get(&page).copied().unwrap_or(0),
                        page,
                        level: l,
                        x: i * 512,
                        y: j * 512,
                    };
                    let (tw, th) = k.size();
                    if tw <= 0 || th <= 0 {
                        continue;
                    }
                    let dx = x + i as f32 * step;
                    let dy = y + j as f32 * step;
                    if let Some((tex, age)) = self.textures.get_mut(&k) {
                        *age = self.epoch;
                        snap.append_texture(
                            tex,
                            &gtk::graphene::Rect::new(
                                dx,
                                dy,
                                tex.width() as f32 * z / s,
                                tex.height() as f32 * z / s,
                            ),
                        );
                    } else if (l == level || l == -3) && !self.failed.contains(&k) {
                        let distance = (dx + tw.min(512) as f32 * z / s / 2. - w / 2.)
                            .hypot(dy + th.min(512) as f32 * z / s / 2. - h / 2.);
                        let later = depth as f32 + if l == -3 { 0. } else { 1. };
                        self.queue.push((distance + later * (w + h), k));
                    }
                }
            }
        }
        snap.pop();
    }

    /// Asks for the missing tiles, nearest to the middle first, and drops old ones.
    pub fn end(&mut self, request: bool) {
        if request {
            self.queue.sort_by(|a, b| b.0.total_cmp(&a.0));
            let _ = self.pdf.jobs.send(Batch {
                tiles: self.queue.drain(..).map(|(_, k)| k).collect(),
                hidden: self.pdf.hidden.clone(),
            });
        }
        const CACHE_BYTES: usize = 128 * 1024 * 1024;
        let bytes = |t: &gdk::MemoryTexture| (t.width() * t.height() * 3) as usize;
        let mut used: usize = self.textures.values().map(|(tex, _)| bytes(tex)).sum();
        if used > CACHE_BYTES {
            let mut old: Vec<_> = self
                .textures
                .iter()
                .filter(|(_, (_, age))| *age < self.epoch)
                .map(|(k, (tex, age))| (k.level == -3, *age, *k, bytes(tex)))
                .collect();
            old.sort_by_key(|e| (e.0, e.1));
            for (_, _, k, n) in old {
                self.textures.remove(&k);
                used -= n;
                if used <= CACHE_BYTES {
                    break;
                }
            }
        }
    }
}
