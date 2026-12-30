use crate::annotations::Id;
use crate::map::{CELL_H, CELL_W, MARGIN, PAGE_H, PAGE_W, View};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Serialize, Deserialize)]
pub struct Stroke {
    #[serde(default)]
    pub pdf: Option<PdfTarget>,
    pub points: Vec<(f64, f64, f64)>,
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PdfTarget {
    pub page: i32,
    pub id: String,
    pub left: f64,
    pub top: f64,
    pub scale: f64,
    pub bounds: [f32; 4],
}
impl PdfTarget {
    fn at(m: &crate::map::Map, x: f64, y: f64) -> Option<Self> {
        let (wx, wy) = m.view.world(x, y);
        let page = m.page_at_world(wx, wy)?;
        let bounds = *m.pdf.bounds.get(&page)?;
        let [x0, y0, x1, y1] = bounds.map(f64::from);
        let (px, py, w, h) = m.page_rect(page);
        let scale = (w / (x1 - x0)).min(h / (y1 - y0));
        let left = px + (w - (x1 - x0) * scale) / 2.;
        let top = py + (h - (y1 - y0) * scale) / 2.;
        let target = Self {
            page,
            id: gtk::glib::uuid_string_random().to_string(),
            left,
            top,
            scale,
            bounds,
        };
        target.contains(wx, wy).then_some(target)
    }
    fn contains(&self, x: f64, y: f64) -> bool {
        let [x0, y0, x1, y1] = self.bounds.map(f64::from);
        (self.left..=self.left + (x1 - x0) * self.scale).contains(&x)
            && (self.top..=self.top + (y1 - y0) * self.scale).contains(&y)
    }
}
impl Stroke {
    fn new(pdf: Option<PdfTarget>) -> Self {
        Self {
            pdf,
            points: Vec::new(),
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        }
    }

    fn push(&mut self, x: f64, y: f64, p: f64) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
        self.points.push((x, y, p));
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) enum HistoryEntry {
    Hide(Id),
    AddStroke(Stroke),
    ClearAll(Vec<Stroke>),
}

#[derive(Default)]
pub struct Ink {
    pub strokes: Vec<Stroke>,
    pub hidden: HashSet<Id>,
    pub(crate) branch: Option<usize>,
    pub(crate) undo_stack: Vec<HistoryEntry>,
    pub(crate) redo_stack: Vec<HistoryEntry>,
    pub pressure: Option<f64>,
    pub active_stroke: bool,
    pub pdf_mode: bool,
    left_page: bool,
    version: u64,
}

impl Ink {
    pub(crate) fn restore(history: Vec<HistoryEntry>, cursor: usize) -> Self {
        let mut ink = Self::default();
        ink.redo_stack = history.into_iter().rev().collect();
        for _ in 0..cursor {
            ink.redo();
        }
        ink
    }
    fn record(&mut self, edit: HistoryEntry) {
        let n = self.undo_stack.len();
        self.branch = Some(self.branch.unwrap_or(n).min(n));
        self.redo_stack.clear();
        self.undo_stack.push(edit);
        self.version += 1;
    }
    pub fn hide(&mut self, id: Id) {
        if !self.active_stroke && self.hidden.insert(id.clone()) {
            self.record(HistoryEntry::Hide(id));
        }
    }

    pub fn begin_stroke(&mut self, m: &crate::map::Map, x: f64, y: f64, pressure: Option<f64>) {
        let v = m.view;
        if v.z <= 0. || self.active_stroke {
            return;
        }
        let target = if self.pdf_mode {
            let Some(page) = PdfTarget::at(m, x, y) else {
                return;
            };
            Some(page)
        } else {
            None
        };
        self.left_page = false;
        self.strokes.push(Stroke::new(target));
        self.active_stroke = true;
        self.push(v, x, y, pressure);
    }

    pub fn push(&mut self, v: View, x: f64, y: f64, pressure: Option<f64>) {
        if v.z <= 0. || !self.active_stroke {
            return;
        }
        let (wx, wy) = v.world(x, y);
        if let Some(stroke) = self.strokes.last_mut() {
            if self.left_page || stroke.pdf.as_ref().is_some_and(|p| !p.contains(wx, wy)) {
                self.left_page = true;
                return;
            }
            stroke.push(wx, wy, pressure.unwrap_or(0.55).clamp(0., 1.));
            self.pressure = pressure;
            self.version += 1;
        }
    }

    pub fn end_stroke(&mut self) {
        if !self.active_stroke {
            return;
        }
        self.active_stroke = false;
        if let Some(stroke) = self.strokes.last() {
            if stroke.points.is_empty() {
                self.strokes.pop();
            } else {
                self.record(HistoryEntry::AddStroke(stroke.clone()));
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn has_strokes(&self) -> bool {
        self.strokes.iter().any(|s| s.pdf.is_none())
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn undo(&mut self) -> bool {
        if self.active_stroke {
            return false;
        }
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };
        match entry {
            HistoryEntry::Hide(id) => {
                self.hidden.remove(&id);
                self.redo_stack.push(HistoryEntry::Hide(id));
            }
            HistoryEntry::AddStroke(stroke) => {
                self.strokes.pop();
                self.redo_stack.push(HistoryEntry::AddStroke(stroke));
            }
            HistoryEntry::ClearAll(prev) => {
                self.strokes = prev.clone();
                self.redo_stack.push(HistoryEntry::ClearAll(prev));
            }
        }
        self.version += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.active_stroke {
            return false;
        }
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };
        match entry {
            HistoryEntry::Hide(id) => {
                self.hidden.insert(id.clone());
                self.undo_stack.push(HistoryEntry::Hide(id));
            }
            HistoryEntry::AddStroke(stroke) => {
                self.strokes.push(stroke.clone());
                self.undo_stack.push(HistoryEntry::AddStroke(stroke));
            }
            HistoryEntry::ClearAll(prev) => {
                self.strokes.retain(|s| s.pdf.is_some());
                self.undo_stack.push(HistoryEntry::ClearAll(prev));
            }
        }
        self.version += 1;
        true
    }

    pub fn clear_all(&mut self) -> bool {
        if self.active_stroke || !self.has_strokes() {
            return false;
        }
        let prev = self.strokes.clone();
        self.strokes.retain(|s| s.pdf.is_some());
        self.record(HistoryEntry::ClearAll(prev));
        true
    }

    /// Collect page indices that have strokes overlapping them, for minimap markers.
    pub fn inked_pages(&self, cols: i32, total_pages: i32) -> HashSet<i32> {
        let mut set = HashSet::new();
        if cols <= 0 || total_pages <= 0 {
            return set;
        }
        let max_row = (total_pages - 1) / cols;
        for stroke in &self.strokes {
            if stroke.points.is_empty() {
                continue;
            }
            let c0 = ((stroke.min_x - MARGIN) / CELL_W).floor() as i32;
            let c1 = ((stroke.max_x - MARGIN) / CELL_W).floor() as i32;
            let r0 = ((stroke.min_y - MARGIN) / CELL_H).floor() as i32;
            let r1 = ((stroke.max_y - MARGIN) / CELL_H).floor() as i32;
            for r in r0.max(0)..=r1.min(max_row) {
                for c in c0.max(0)..=c1.min(cols - 1) {
                    let page = r * cols + c;
                    if page >= 0 && page < total_pages {
                        let px = MARGIN + c as f64 * CELL_W;
                        let py = MARGIN + r as f64 * CELL_H;
                        if stroke.max_x >= px - 12.
                            && stroke.min_x <= px + PAGE_W + 12.
                            && stroke.max_y >= py - 12.
                            && stroke.min_y <= py + PAGE_H + 12.
                        {
                            set.insert(page);
                        }
                    }
                }
            }
        }
        set
    }

    pub fn draw(&self, c: &gtk::cairo::Context, v: View, view_w: f64, view_h: f64) {
        if self.strokes.is_empty() || v.z <= 0. {
            return;
        }
        let (vis_min_x, vis_min_y) = v.world(-16., -16.);
        let (vis_max_x, vis_max_y) = v.world(view_w + 16., view_h + 16.);

        let _ = c.save();
        c.translate(v.x, v.y);
        c.scale(v.z, v.z);

        c.set_line_cap(gtk::cairo::LineCap::Round);
        for stroke in &self.strokes {
            if stroke.points.is_empty()
                || stroke.max_x < vis_min_x
                || stroke.min_x > vis_max_x
                || stroke.max_y < vis_min_y
                || stroke.min_y > vis_max_y
            {
                continue;
            }
            if let Some(&first) = stroke.points.first() {
                if stroke.pdf.is_some() {
                    c.set_source_rgb(1., 0.247059, 0.247059)
                } else {
                    c.set_source_rgb(0.94, 0.2, 0.09)
                }
                let mut prev = first;
                for &(x, y, p) in &stroke.points {
                    c.set_line_width(
                        stroke
                            .pdf
                            .as_ref()
                            .map_or(0.6 + 3.4 * p, |t| 2. * t.scale)
                            .max(1. / v.z),
                    );
                    c.move_to(prev.0, prev.1);
                    c.line_to(x, y);
                    let _ = c.stroke();
                    prev = (x, y, p);
                }
            }
        }
        let _ = c.restore();
    }
}
