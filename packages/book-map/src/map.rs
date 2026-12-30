use crate::pdf::{Renderer, Tile};
use gtk::{
    gdk, glib,
    graphene::{Rect, Size},
    gsk,
    prelude::*,
};
use std::collections::{HashMap, HashSet};

pub const PAGE_W: f64 = 612.0;
pub const PAGE_H: f64 = 792.0;
pub const CELL_W: f64 = 660.0;
pub const CELL_H: f64 = 840.0;
pub const MARGIN: f64 = 24.0;
pub const MIN_ZOOM: f64 = 0.003;
pub const MAX_ZOOM: f64 = 8.0;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl View {
    pub fn world(self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.x) / self.z, (y - self.y) / self.z)
    }

    pub fn zoom(&mut self, x: f64, y: f64, f: f64) {
        let (u, v) = self.world(x, y);
        self.z = (self.z * f).clamp(MIN_ZOOM, MAX_ZOOM);
        self.x = x - u * self.z;
        self.y = y - v * self.z;
    }

    pub fn centered_on(wx: f64, wy: f64, z: f64, vw: f64, vh: f64) -> Self {
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            x: vw / 2.0 - wx * z,
            y: vh / 2.0 - wy * z,
            z,
        }
    }
}

pub struct Map {
    pub pdf: Renderer,
    pub view: View,
    pub cols: i32,
    textures: HashMap<Tile, (gdk::MemoryTexture, u64)>,
    failed: HashSet<Tile>,
    pub dirty: bool,
    epoch: u64,
    revisions: HashMap<i32, u64>,
    size: (i32, i32),
    pub missing: usize,
}

impl Map {
    pub fn new(pdf: Renderer) -> Self {
        let cols = ((pdf.pages as f64 * 2.).sqrt().ceil() as i32).clamp(1, pdf.pages.max(1));
        Self {
            pdf,
            cols,
            view: View::default(),
            textures: HashMap::new(),
            failed: HashSet::new(),
            dirty: true,
            epoch: 0,
            revisions: HashMap::new(),
            size: (0, 0),
            missing: 0,
        }
    }

    pub fn set_hidden(&mut self, hidden: &HashSet<crate::annotations::Id>) {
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
        self.pdf.hidden = std::sync::Arc::new(hidden.clone());
        self.dirty = true;
    }
    pub fn rows(&self) -> i32 {
        (self.pdf.pages + self.cols - 1) / self.cols
    }

    pub fn content_size(&self) -> (f64, f64) {
        (self.cols as f64 * CELL_W, self.rows() as f64 * CELL_H)
    }

    pub fn viewport_size(&self) -> (f64, f64) {
        (self.size.0 as f64, self.size.1 as f64)
    }

    pub fn page_rect(&self, page: i32) -> (f64, f64, f64, f64) {
        let x = MARGIN + (page % self.cols) as f64 * CELL_W;
        let y = MARGIN + (page / self.cols) as f64 * CELL_H;
        (x, y, PAGE_W, PAGE_H)
    }

    pub fn fit_view(&self, w: f64, h: f64) -> View {
        let (a, b) = self.content_size();
        // Reserve balanced breathing room around the floating corner pills and bottom dock
        let top_pad = 58.0_f64.min(h * 0.10);
        let bot_pad = 68.0_f64.min(h * 0.12);
        let side_pad = 28.0_f64.min(w * 0.04);
        let avail_w = (w - side_pad * 2.0).max(1.0);
        let avail_h = (h - top_pad - bot_pad).max(1.0);
        let z = (avail_w / a).min(avail_h / b).clamp(MIN_ZOOM, MAX_ZOOM);
        View {
            x: side_pad + (avail_w - z * a) / 2.0,
            y: top_pad + (avail_h - z * b) / 2.0,
            z,
        }
    }

    pub fn fit(&mut self, w: f64, h: f64) {
        self.view = self.fit_view(w, h);
        self.dirty = true;
    }

    pub fn page_focus_view(&self, page: i32, w: f64, h: f64) -> View {
        let (px, py, pw, ph) = self.page_rect(page);
        let avail_w = (w - 64.0).max(120.0);
        let avail_h = (h - 116.0).max(160.0);
        let z = (avail_w / pw).min(avail_h / ph).clamp(MIN_ZOOM, MAX_ZOOM);
        // Slightly bias upward so the floating bottom dock never covers the page bottom
        let center_y = (h - 32.0) / 2.0;
        View {
            x: w / 2.0 - (px + pw / 2.0) * z,
            y: center_y - (py + ph / 2.0) * z,
            z,
        }
    }

    pub fn page_at_world(&self, wx: f64, wy: f64) -> Option<i32> {
        let col = ((wx - MARGIN) / CELL_W).floor() as i32;
        let row = ((wy - MARGIN) / CELL_H).floor() as i32;
        if col < 0 || col >= self.cols || row < 0 || row >= self.rows() {
            return None;
        }
        let page = row * self.cols + col;
        if page < 0 || page >= self.pdf.pages {
            return None;
        }
        let (px, py, pw, ph) = self.page_rect(page);
        if wx >= px && wx <= px + pw && wy >= py && wy <= py + ph {
            Some(page)
        } else {
            None
        }
    }

    /// Forgiving page hit-test that includes the narrow gutter between pages.
    pub fn page_cell_at_world(&self, wx: f64, wy: f64) -> Option<i32> {
        let (cw, ch) = self.content_size();
        if wx < 0.0 || wy < 0.0 || wx > cw || wy > ch {
            return None;
        }
        let col = (wx / CELL_W).floor().clamp(0.0, (self.cols - 1) as f64) as i32;
        let row = (wy / CELL_H).floor().clamp(0.0, (self.rows() - 1) as f64) as i32;
        let page = row * self.cols + col;
        (page >= 0 && page < self.pdf.pages).then_some(page)
    }

    pub fn center_page(&self, w: f64, h: f64) -> Option<i32> {
        if self.view.z <= 0. || w <= 0. || h <= 0. {
            return None;
        }
        let (wx, wy) = self.view.world(w / 2.0, h / 2.0);
        if let Some(p) = self.page_at_world(wx, wy) {
            return Some(p);
        }
        // Fallback: nearest page cell if center lies in the gutter between pages
        let col = ((wx - MARGIN) / CELL_W).floor() as i32;
        let row = ((wy - MARGIN) / CELL_H).floor() as i32;
        if col < 0 || col >= self.cols || row < 0 || row >= self.rows() {
            return None;
        }
        let page = row * self.cols + col;
        (page >= 0 && page < self.pdf.pages).then_some(page)
    }

    pub fn is_fitted(&self, w: f64, h: f64) -> bool {
        if self.view.z <= 0. || w <= 0. || h <= 0. {
            return true;
        }
        let fit = self.fit_view(w, h);
        (self.view.z / fit.z - 1.0).abs() < 0.08 && self.visible_fraction(w, h) >= 0.92
    }

    pub fn visible_fraction(&self, w: f64, h: f64) -> f64 {
        if self.view.z <= 0. || w <= 0. || h <= 0. {
            return 1.0;
        }
        let (cw, ch) = self.content_size();
        let (x0, y0) = self.view.world(0.0, 0.0);
        let (x1, y1) = self.view.world(w, h);
        let ix = (x1.min(cw) - x0.max(0.0)).max(0.0);
        let iy = (y1.min(ch) - y0.max(0.0)).max(0.0);
        let total = cw * ch;
        if total <= 0. { 1.0 } else { (ix * iy) / total }
    }

    pub fn update(&mut self, pic: &gtk::Picture) -> bool {
        let size = (pic.width(), pic.height());
        if size.0 < 1 || size.1 < 1 {
            return false;
        }
        if self.size != size {
            let (new_w, new_h) = (size.0 as f64, size.1 as f64);
            if self.view.z == 0. {
                self.fit(new_w, new_h);
            } else if self.size.0 > 0 && self.size.1 > 0 {
                let (old_w, old_h) = (self.size.0 as f64, self.size.1 as f64);
                if self.is_fitted(old_w, old_h) {
                    self.fit(new_w, new_h);
                } else {
                    let (cx, cy) = self.view.world(old_w / 2.0, old_h / 2.0);
                    self.view = View::centered_on(cx, cy, self.view.z, new_w, new_h);
                }
            }
            self.size = size;
            self.dirty = true;
        }
        let mut changed = self.dirty;
        for crate::pdf::Rendered {
            tile: k,
            data,
            annotations,
        } in self.pdf.results.try_iter().take(20)
        {
            if k.revision != self.revisions.get(&k.page).copied().unwrap_or(0) {
                continue;
            }
            if let Some((bounds, items)) = annotations {
                self.pdf.bounds.insert(k.page, bounds);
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
        if !changed {
            return false;
        }
        self.epoch += 1;
        let (w, h) = (size.0 as f32, size.1 as f32);
        let z = self.view.z as f32;
        let level = (z * pic.scale_factor() as f32).log2().ceil().clamp(-3., 4.) as i32;
        let snap = gtk::Snapshot::new();

        // Calm dark archival desk surface
        snap.append_color(
            &gdk::RGBA::new(0.102, 0.114, 0.137, 1.0),
            &Rect::new(0., 0., w, h),
        );

        let page_screen_w = PAGE_W as f32 * z;
        let page_screen_h = PAGE_H as f32 * z;

        // Collect visible pages once so we can choose crisp vs soft shadows adaptively
        let mut visible_pages = Vec::new();
        for page in 0..self.pdf.pages {
            let x = self.view.x as f32
                + (MARGIN as f32 + (page % self.cols) as f32 * CELL_W as f32) * z;
            let y = self.view.y as f32
                + (MARGIN as f32 + (page / self.cols) as f32 * CELL_H as f32) * z;
            if x >= w || y >= h || x + page_screen_w <= 0. || y + page_screen_h <= 0. {
                continue;
            }
            visible_pages.push((page, x, y));
        }

        let soft_shadow = visible_pages.len() <= 36 && page_screen_w >= 72.0;
        let paper_base = gdk::RGBA::new(0.975, 0.973, 0.965, 1.0);
        let shadow_color = gdk::RGBA::new(0.0, 0.0, 0.0, 0.38);
        let fast_shadow = gdk::RGBA::new(0.0, 0.0, 0.0, 0.30);

        let mut queue = vec![];
        for (page, x, y) in visible_pages {
            let bounds = Rect::new(x, y, page_screen_w, page_screen_h);
            if soft_shadow {
                let outline = gsk::RoundedRect::from_rect(bounds, 0.0);
                snap.append_outset_shadow(&outline, &shadow_color, 0.0, 4.0, 0.0, 14.0);
            } else if page_screen_w >= 6.0 {
                let d = (page_screen_w * 0.04).clamp(1.0, 3.0);
                snap.append_color(
                    &fast_shadow,
                    &Rect::new(x + d * 0.5, y + d, page_screen_w, page_screen_h),
                );
            }
            snap.append_color(&paper_base, &bounds);
            snap.push_clip(&bounds);
            for l in -3..=level {
                let s = 2f32.powi(l);
                let step = 512. * z / s;
                for i in ((-x / step).floor() as i32).max(0)
                    ..((w - x).min(page_screen_w) / step).ceil() as i32
                {
                    for j in ((-y / step).floor() as i32).max(0)
                        ..((h - y).min(page_screen_h) / step).ceil() as i32
                    {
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
                                &Rect::new(
                                    dx,
                                    dy,
                                    tex.width() as f32 * z / s,
                                    tex.height() as f32 * z / s,
                                ),
                            );
                        } else if (l == level || l == -3) && !self.failed.contains(&k) {
                            let distance = (dx + tw.min(512) as f32 * z / s / 2. - w / 2.)
                                .hypot(dy + th.min(512) as f32 * z / s / 2. - h / 2.);
                            queue.push((distance + if l == -3 { 0. } else { w + h }, k));
                        }
                    }
                }
            }
            snap.pop();
        }
        self.missing = queue.len();
        if self.dirty {
            queue.sort_by(|a, b| b.0.total_cmp(&a.0));
            let _ = self.pdf.jobs.send(crate::pdf::Batch {
                tiles: queue.into_iter().map(|(_, k)| k).collect(),
                hidden: self.pdf.hidden.clone(),
            });
            self.dirty = false;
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
        pic.set_paintable(snap.to_paintable(Some(&Size::new(w, h))).as_ref());
        true
    }

    pub fn failures(&self) -> usize {
        self.failed.len()
    }
}
