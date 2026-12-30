use crate::view::Rect;
use gtk::{cairo, gdk, prelude::*};
use std::{cell::Cell, f64::consts::PI, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Export,
    Hand,
    Pen,
    Undo,
    Redo,
    ZoomOut,
    ZoomIn,
    Overview,
    FullscreenEnter,
    FullscreenExit,
    Add,
    Previous,
    Next,
    Close,
}

/// Creates a crisp, theme-independent vector icon widget drawn via Cairo.
/// Uses the widget's CSS color so hover, active, and disabled states work naturally.
pub fn icon_widget(kind: IconKind, size: i32) -> (gtk::DrawingArea, Rc<Cell<IconKind>>) {
    let state = Rc::new(Cell::new(kind));
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);

    let state_draw = state.clone();
    area.set_draw_func(move |w, cr, width, height| {
        let area = Rect::new(0., 0., width as f64, height as f64);
        draw_icon(cr, state_draw.get(), area, w.color());
    });

    (area, state)
}

/// Draws an icon in the middle of `area`.
pub fn draw_icon(cr: &cairo::Context, kind: IconKind, area: Rect, color: gdk::RGBA) {
    let s = area.w.min(area.h);
    let _ = cr.save();
    cr.translate(area.x + (area.w - s) / 2.0, area.y + (area.h - s) / 2.0);
    cr.scale(s / 20.0, s / 20.0);
    cr.set_source_rgba(
        color.red() as f64,
        color.green() as f64,
        color.blue() as f64,
        color.alpha() as f64,
    );
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.set_line_width(1.65);

    match kind {
        IconKind::Export => {
            cr.move_to(10., 2.);
            cr.line_to(10., 13.);
            cr.move_to(6., 9.);
            cr.line_to(10., 13.);
            cr.line_to(14., 9.);
            cr.move_to(3., 12.);
            cr.line_to(3., 17.);
            cr.line_to(17., 17.);
            cr.line_to(17., 12.);
            let _ = cr.stroke();
        }
        IconKind::Hand => draw_hand(cr),
        IconKind::Pen => draw_pen(cr, color.alpha() as f64),
        IconKind::Undo => draw_undo(cr),
        IconKind::Redo => draw_redo(cr),
        IconKind::ZoomOut => draw_zoom_out(cr),
        IconKind::ZoomIn => draw_zoom_in(cr),
        IconKind::Overview => draw_overview(cr),
        IconKind::FullscreenEnter => draw_fullscreen_enter(cr),
        IconKind::FullscreenExit => draw_fullscreen_exit(cr),
        IconKind::Add => draw_add(cr),
        IconKind::Close => draw_lines(cr, &[(5., 5., 15., 15.), (15., 5., 5., 15.)]),
        IconKind::Previous => draw_triangle(cr, 14.5, 5.5),
        IconKind::Next => draw_triangle(cr, 5.5, 14.5),
    }
    let _ = cr.restore();
}

fn draw_lines(cr: &cairo::Context, lines: &[(f64, f64, f64, f64)]) {
    for &(x0, y0, x1, y1) in lines {
        cr.move_to(x0, y0);
        cr.line_to(x1, y1);
    }
    let _ = cr.stroke();
}

/// A sheet with a plus, so that it does not look like the zoom button.
fn draw_add(cr: &cairo::Context) {
    cr.move_to(15., 8.);
    cr.line_to(15., 3.);
    cr.line_to(4., 3.);
    cr.line_to(4., 17.);
    cr.line_to(9., 17.);
    draw_lines(cr, &[(14., 11., 14., 18.), (10.5, 14.5, 17.5, 14.5)]);
}

fn draw_triangle(cr: &cairo::Context, base: f64, tip: f64) {
    cr.move_to(base, 4.);
    cr.line_to(tip, 10.);
    cr.line_to(base, 16.);
    cr.close_path();
    let _ = cr.fill();
}

fn draw_hand(cr: &cairo::Context) {
    // Crisp, airy open-hand pan icon with clean outline separation
    cr.set_line_width(1.45);
    // Thumb + index + middle + ring + pinky as one continuous silhouette
    cr.move_to(7.2, 11.4);
    cr.line_to(5.4, 9.5);
    cr.curve_to(4.6, 8.7, 3.3, 9.6, 4.0, 10.6);
    cr.line_to(6.3, 14.2);
    cr.curve_to(7.5, 16.2, 9.2, 17.2, 11.5, 17.2);
    cr.curve_to(14.5, 17.2, 16.4, 15.2, 16.4, 12.1);
    // Pinky
    cr.line_to(16.4, 7.6);
    cr.curve_to(16.4, 6.5, 14.6, 6.5, 14.6, 7.6);
    cr.line_to(14.6, 10.0);
    // Ring finger
    cr.line_to(14.6, 5.2);
    cr.curve_to(14.6, 4.0, 12.5, 4.0, 12.5, 5.2);
    cr.line_to(12.5, 9.6);
    // Middle finger
    cr.line_to(12.5, 3.8);
    cr.curve_to(12.5, 2.6, 10.3, 2.6, 10.3, 3.8);
    cr.line_to(10.3, 9.6);
    // Index finger
    cr.line_to(10.3, 5.0);
    cr.curve_to(10.3, 3.8, 8.2, 3.8, 8.2, 5.0);
    cr.line_to(8.2, 11.0);
    let _ = cr.stroke();
}

fn draw_pen(cr: &cairo::Context, alpha: f64) {
    // Sleek angled stylus/pen body
    cr.move_to(13.4, 3.6);
    cr.line_to(16.4, 6.6);
    cr.line_to(7.8, 15.2);
    cr.line_to(4.2, 16.0);
    cr.line_to(5.0, 12.4);
    cr.close_path();
    let _ = cr.stroke();

    // Subtle collar line
    cr.move_to(11.6, 5.4);
    cr.line_to(14.6, 8.4);
    let _ = cr.stroke();

    // Vermilion ink droplet / stroke cue at nib tip
    cr.set_source_rgba(0.94, 0.24, 0.12, alpha);
    cr.arc(3.8, 16.3, 1.45, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn draw_undo(cr: &cairo::Context) {
    // Arrowhead
    cr.move_to(7.2, 5.0);
    cr.line_to(3.8, 8.2);
    cr.line_to(7.2, 11.4);
    let _ = cr.stroke();

    // Curved shaft
    cr.move_to(4.2, 8.2);
    cr.line_to(11.8, 8.2);
    cr.curve_to(14.8, 8.2, 16.4, 10.0, 16.4, 12.4);
    cr.curve_to(16.4, 14.8, 14.6, 16.2, 11.8, 16.2);
    cr.line_to(8.8, 16.2);
    let _ = cr.stroke();
}

fn draw_redo(cr: &cairo::Context) {
    // Arrowhead
    cr.move_to(12.8, 5.0);
    cr.line_to(16.2, 8.2);
    cr.line_to(12.8, 11.4);
    let _ = cr.stroke();

    // Curved shaft
    cr.move_to(15.8, 8.2);
    cr.line_to(8.2, 8.2);
    cr.curve_to(5.2, 8.2, 3.6, 10.0, 3.6, 12.4);
    cr.curve_to(3.6, 14.8, 5.4, 16.2, 8.2, 16.2);
    cr.line_to(11.2, 16.2);
    let _ = cr.stroke();
}

fn draw_zoom_out(cr: &cairo::Context) {
    cr.move_to(5.2, 10.0);
    cr.line_to(14.8, 10.0);
    let _ = cr.stroke();
}

fn draw_zoom_in(cr: &cairo::Context) {
    cr.move_to(5.2, 10.0);
    cr.line_to(14.8, 10.0);
    cr.move_to(10.0, 5.2);
    cr.line_to(10.0, 14.8);
    let _ = cr.stroke();
}

fn draw_overview(cr: &cairo::Context) {
    // 3x2 miniature book-page grid: visually depicts the Book Map itself
    cr.set_line_width(1.35);
    let cols = [3.2, 8.3, 13.4];
    let rows = [4.2, 11.2];
    for &y in &rows {
        for &x in &cols {
            rounded_rect(cr, x, y, 3.4, 4.6, 0.65);
            let _ = cr.stroke();
        }
    }
}

fn draw_fullscreen_enter(cr: &cairo::Context) {
    // Four outward corner brackets
    let d = 3.8;
    // Top-left
    cr.move_to(4.0, 4.0 + d);
    cr.line_to(4.0, 4.0);
    cr.line_to(4.0 + d, 4.0);
    // Top-right
    cr.move_to(16.0 - d, 4.0);
    cr.line_to(16.0, 4.0);
    cr.line_to(16.0, 4.0 + d);
    // Bottom-right
    cr.move_to(16.0, 16.0 - d);
    cr.line_to(16.0, 16.0);
    cr.line_to(16.0 - d, 16.0);
    // Bottom-left
    cr.move_to(4.0 + d, 16.0);
    cr.line_to(4.0, 16.0);
    cr.line_to(4.0, 16.0 - d);
    let _ = cr.stroke();
}

fn draw_fullscreen_exit(cr: &cairo::Context) {
    // Four inward corner brackets
    let d = 3.6;
    // Top-left
    cr.move_to(4.0, 8.2);
    cr.line_to(8.2, 8.2);
    cr.line_to(8.2, 8.2 - d);
    // Top-right
    cr.move_to(11.8, 8.2 - d);
    cr.line_to(11.8, 8.2);
    cr.line_to(16.0, 8.2);
    // Bottom-right
    cr.move_to(16.0, 11.8);
    cr.line_to(11.8, 11.8);
    cr.line_to(11.8, 11.8 + d);
    // Bottom-left
    cr.move_to(8.2, 11.8 + d);
    cr.line_to(8.2, 11.8);
    cr.line_to(4.0, 11.8);
    let _ = cr.stroke();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}
