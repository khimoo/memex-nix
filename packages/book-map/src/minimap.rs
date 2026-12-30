use crate::{
    desk::Desk,
    view::{Rect, View},
};
use gtk::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

const PAD: f64 = 8.0;

pub struct Minimap {
    pub revealer: gtk::Revealer,
    area: gtk::DrawingArea,
}

/// Maps the desk to the minimap.
fn map(bounds: Rect, w: f64, h: f64) -> View {
    let z = ((w - PAD * 2.) / bounds.w).min((h - PAD * 2.) / bounds.h);
    View {
        x: w / 2. - (bounds.x + bounds.w / 2.) * z,
        y: h / 2. - (bounds.y + bounds.h / 2.) * z,
        z,
    }
}

impl Minimap {
    pub fn new(desk: Rc<RefCell<Desk>>) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_content_width(168);
        area.set_content_height(120);
        area.set_cursor_from_name(Some("pointer"));
        area.set_tooltip_text(Some("クリックまたはドラッグで移動"));

        let d = desk.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let d = d.borrow();
            let Some(bounds) = d.bounds() else { return };
            let (w, h) = (w as f64, h as f64);
            let m = map(bounds, w, h);
            for (card, inked) in d.overview() {
                let r = m.screen(card);
                if inked {
                    cr.set_source_rgba(0.95, 0.30, 0.16, 0.88);
                } else {
                    cr.set_source_rgba(0.90, 0.92, 0.96, 0.4);
                }
                cr.rectangle(r.x, r.y, r.w.max(1.4), r.h.max(1.8));
                let _ = cr.fill();
            }
            let (vw, vh) = d.size();
            let (x, y) = d.view().world(0., 0.);
            let window = Rect::new(x, y, vw / d.zoom(), vh / d.zoom());
            let inside = Rect::new(1., 1., w - 2., h - 2.);
            if let Some(r) = m.screen(window).overlap(inside) {
                cr.rectangle(r.x, r.y, r.w.max(4.), r.h.max(4.));
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.13);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.86);
                cr.set_line_width(1.25);
                let _ = cr.stroke();
            }
        });

        let navigate = Rc::new(glib::clone!(
            #[weak]
            area,
            move |x: f64, y: f64| {
                let mut d = desk.borrow_mut();
                if let Some(b) = d.bounds() {
                    let m = map(b, area.width() as f64, area.height() as f64);
                    let (x, y) = m.world(x, y);
                    d.center(x.clamp(b.x, b.right()), y.clamp(b.y, b.bottom()));
                }
            }
        ));
        let drag = gtk::GestureDrag::new();
        let start = Rc::new(Cell::new((0.0, 0.0)));
        drag.connect_drag_begin(glib::clone!(
            #[strong]
            navigate,
            #[strong]
            start,
            move |_, x, y| {
                start.set((x, y));
                navigate(x, y);
            }
        ));
        drag.connect_drag_update(move |_, dx, dy| {
            let (x, y) = start.get();
            navigate(x + dx, y + dy);
        });
        area.add_controller(drag);

        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("floating-surface");
        frame.append(&area);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(200)
            .can_target(false)
            .halign(gtk::Align::End)
            .valign(gtk::Align::End)
            .margin_end(16)
            .margin_bottom(16)
            .child(&frame)
            .build();
        Self { revealer, area }
    }

    /// Shows the minimap while a part of the desk is out of the window.
    pub fn sync(&self, d: &Desk) {
        let (w, h) = d.size();
        let window = Rect::new(0., 0., w, h).grow(24.);
        let hidden = d.bounds().is_some_and(|b| {
            let all = d.view().screen(b);
            let seen = all.overlap(window).map_or(0., |r| r.w * r.h);
            seen < all.w * all.h * 0.82
        });
        let show = hidden && w >= 680.;
        self.revealer.set_reveal_child(show);
        self.revealer.set_can_target(show);
        self.area.queue_draw();
    }
}
