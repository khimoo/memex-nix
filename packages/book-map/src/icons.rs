use gtk::{cairo, prelude::*};
use std::{cell::Cell, f64::consts::PI, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Export,
    Hand,
    Pen,
    Undo,
    Redo,
    ClearInk,
    ZoomOut,
    ZoomIn,
    Overview,
    FullscreenEnter,
    FullscreenExit,
    Warn,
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
        let color = w.color();
        let s = width.min(height) as f64;
        let _ = cr.save();
        cr.translate((width as f64 - s) / 2.0, (height as f64 - s) / 2.0);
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

        match state_draw.get() {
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
            IconKind::ClearInk => draw_clear_ink(cr),
            IconKind::ZoomOut => draw_zoom_out(cr),
            IconKind::ZoomIn => draw_zoom_in(cr),
            IconKind::Overview => draw_overview(cr),
            IconKind::FullscreenEnter => draw_fullscreen_enter(cr),
            IconKind::FullscreenExit => draw_fullscreen_exit(cr),
            IconKind::Warn => draw_warn(cr),
        }
        let _ = cr.restore();
    });

    (area, state)
}

/// Theme-independent crisp rotating arc indicator for background tile rendering.
pub fn spinner_widget(size: i32) -> (gtk::DrawingArea, Rc<Cell<f64>>) {
    let phase = Rc::new(Cell::new(0.0_f64));
    let area = gtk::DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_halign(gtk::Align::Center);
    area.set_valign(gtk::Align::Center);
    area.set_visible(false);

    let phase_draw = phase.clone();
    area.set_draw_func(move |w, cr, width, height| {
        let color = w.color();
        let cx = width as f64 / 2.0;
        let cy = height as f64 / 2.0;
        let r = (width.min(height) as f64 / 2.0) - 1.5;
        if r <= 1.0 {
            return;
        }
        cr.set_line_width(1.6);
        cr.set_line_cap(cairo::LineCap::Round);
        // Subtle track ring
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64 * 0.24,
        );
        cr.arc(cx, cy, r, 0.0, 2.0 * PI);
        let _ = cr.stroke();
        // Active rotating arc
        let a0 = phase_draw.get();
        cr.set_source_rgba(
            color.red() as f64,
            color.green() as f64,
            color.blue() as f64,
            color.alpha() as f64 * 0.9,
        );
        cr.arc(cx, cy, r, a0, a0 + PI * 1.15);
        let _ = cr.stroke();
    });

    (area, phase)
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

fn draw_clear_ink(cr: &cairo::Context) {
    // Clean eraser block resting on a cleared baseline
    cr.move_to(9.8, 4.4);
    cr.line_to(15.6, 10.2);
    cr.line_to(10.0, 15.8);
    cr.line_to(6.2, 15.8);
    cr.line_to(4.2, 13.8);
    cr.close_path();
    let _ = cr.stroke();

    cr.move_to(7.1, 7.1);
    cr.line_to(12.9, 12.9);
    let _ = cr.stroke();

    // Baseline
    cr.move_to(10.0, 15.8);
    cr.line_to(16.6, 15.8);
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

fn draw_warn(cr: &cairo::Context) {
    cr.set_source_rgba(0.96, 0.72, 0.26, 0.95);
    cr.move_to(10.0, 3.6);
    cr.line_to(16.8, 15.6);
    cr.line_to(3.2, 15.6);
    cr.close_path();
    let _ = cr.stroke();

    cr.move_to(10.0, 8.2);
    cr.line_to(10.0, 11.6);
    let _ = cr.stroke();

    cr.arc(10.0, 13.7, 0.85, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}
