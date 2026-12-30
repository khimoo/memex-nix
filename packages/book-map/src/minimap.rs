use crate::{
    ink::Ink,
    map::{CELL_H, CELL_W, MARGIN, Map, PAGE_H, PAGE_W},
};
use gtk::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

const MAX_W: f64 = 152.0;
const MAX_H: f64 = 104.0;
const PAD: f64 = 8.0;

pub struct Minimap {
    pub revealer: gtk::Revealer,
    pub area: gtk::DrawingArea,
    width: i32,
    height: i32,
}

impl Minimap {
    pub fn new(
        map: Rc<RefCell<Map>>,
        ink: Rc<RefCell<Ink>>,
        on_navigate: impl Fn(f64, f64) + 'static,
    ) -> Self {
        let (cw, ch) = map.borrow().content_size();
        let aspect = if ch > 0. { cw / ch } else { 1.5 };
        let (inner_w, inner_h) = if aspect >= MAX_W / MAX_H {
            (MAX_W, (MAX_W / aspect).max(44.0))
        } else {
            ((MAX_H * aspect).max(52.0), MAX_H)
        };
        let width = (inner_w + PAD * 2.0).round() as i32;
        let height = (inner_h + PAD * 2.0).round() as i32;

        let area = gtk::DrawingArea::new();
        area.set_content_width(width);
        area.set_content_height(height);
        area.add_css_class("minimap-canvas");
        area.set_cursor_from_name(Some("pointer"));
        area.set_tooltip_text(Some("クリックまたはドラッグで移動"));

        let map_draw = map.clone();
        let ink_draw = ink.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let m = map_draw.borrow();
            let i = ink_draw.borrow();
            let (cw, ch) = m.content_size();
            if cw <= 0. || ch <= 0. || m.view.z <= 0. {
                return;
            }
            let avail_w = (w as f64 - PAD * 2.0).max(1.0);
            let avail_h = (h as f64 - PAD * 2.0).max(1.0);
            let scale = (avail_w / cw).min(avail_h / ch);
            let ox = (w as f64 - cw * scale) / 2.0;
            let oy = (h as f64 - ch * scale) / 2.0;

            let inked = i.inked_pages(m.cols, m.pdf.pages);
            let pw = (PAGE_W * scale).max(1.4);
            let ph = (PAGE_H * scale).max(1.8);

            // Draw page grid silhouette
            for page in 0..m.pdf.pages {
                let col = page % m.cols;
                let row = page / m.cols;
                let px = ox + (MARGIN + col as f64 * CELL_W) * scale;
                let py = oy + (MARGIN + row as f64 * CELL_H) * scale;
                if inked.contains(&page) {
                    cr.set_source_rgba(0.95, 0.30, 0.16, 0.88);
                } else {
                    cr.set_source_rgba(0.90, 0.92, 0.96, 0.25);
                }
                cr.rectangle(px, py, pw, ph);
                let _ = cr.fill();
            }

            // Draw current viewport frame
            let (vw, vh) = m.viewport_size();
            if vw > 0. && vh > 0. {
                let (wx0, wy0) = m.view.world(0.0, 0.0);
                let (wx1, wy1) = m.view.world(vw, vh);

                let rx0 = (ox + wx0 * scale).clamp(PAD - 2.0, w as f64 - PAD + 2.0);
                let ry0 = (oy + wy0 * scale).clamp(PAD - 2.0, h as f64 - PAD + 2.0);
                let rx1 = (ox + wx1 * scale).clamp(PAD - 2.0, w as f64 - PAD + 2.0);
                let ry1 = (oy + wy1 * scale).clamp(PAD - 2.0, h as f64 - PAD + 2.0);
                let rw = (rx1 - rx0).max(6.0);
                let rh = (ry1 - ry0).max(6.0);

                cr.set_source_rgba(1.0, 1.0, 1.0, 0.13);
                cr.rectangle(rx0, ry0, rw, rh);
                let _ = cr.fill();

                cr.set_source_rgba(1.0, 1.0, 1.0, 0.86);
                cr.set_line_width(1.25);
                cr.rectangle(
                    rx0 + 0.5,
                    ry0 + 0.5,
                    (rw - 1.0).max(4.0),
                    (rh - 1.0).max(4.0),
                );
                let _ = cr.stroke();
            }
        });

        let to_world = Rc::new(move |x: f64, y: f64, w: f64, h: f64, cw: f64, ch: f64| {
            let avail_w = (w - PAD * 2.0).max(1.0);
            let avail_h = (h - PAD * 2.0).max(1.0);
            let scale = (avail_w / cw).min(avail_h / ch);
            let ox = (w - cw * scale) / 2.0;
            let oy = (h - ch * scale) / 2.0;
            (
                ((x - ox) / scale).clamp(0.0, cw),
                ((y - oy) / scale).clamp(0.0, ch),
            )
        });

        let on_nav = Rc::new(on_navigate);
        let drag = gtk::GestureDrag::new();
        drag.set_button(1);
        let start_pt = Rc::new(std::cell::Cell::new((0.0, 0.0)));

        drag.connect_drag_begin(glib::clone!(
            #[strong]
            map,
            #[strong]
            to_world,
            #[strong]
            on_nav,
            #[strong]
            start_pt,
            #[weak]
            area,
            move |_, x, y| {
                start_pt.set((x, y));
                let (cw, ch) = map.borrow().content_size();
                let (wx, wy) = to_world(x, y, area.width() as f64, area.height() as f64, cw, ch);
                on_nav(wx, wy);
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[strong]
            map,
            #[strong]
            to_world,
            #[strong]
            on_nav,
            #[strong]
            start_pt,
            #[weak]
            area,
            move |_, dx, dy| {
                let (sx, sy) = start_pt.get();
                let (cw, ch) = map.borrow().content_size();
                let (wx, wy) = to_world(
                    sx + dx,
                    sy + dy,
                    area.width() as f64,
                    area.height() as f64,
                    cw,
                    ch,
                );
                on_nav(wx, wy);
            }
        ));
        area.add_controller(drag);

        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("floating-surface");
        frame.add_css_class("minimap-card");
        frame.append(&area);

        let revealer = gtk::Revealer::new();
        revealer.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        revealer.set_transition_duration(200);
        revealer.set_reveal_child(false);
        revealer.set_can_target(false);
        revealer.set_halign(gtk::Align::End);
        revealer.set_valign(gtk::Align::End);
        revealer.set_margin_end(16);
        revealer.set_margin_bottom(16);
        revealer.set_child(Some(&frame));

        Self {
            revealer,
            area,
            width,
            height,
        }
    }

    pub fn set_visible_state(&self, show: bool, interactive: bool) {
        if self.revealer.reveals_child() != show {
            self.revealer.set_reveal_child(show);
        }
        self.revealer.set_can_target(show && interactive);
    }

    pub fn queue_draw(&self) {
        if self.revealer.reveals_child() {
            self.area.queue_draw();
        }
    }

    #[allow(dead_code)]
    pub fn size(&self) -> (i32, i32) {
        (self.width, self.height)
    }
}
