mod annotations;
mod desk;
mod export;
mod icons;
mod ink;
mod map;
mod minimap;
mod pdf;
mod store;

use gtk::{cairo, gdk, glib, prelude::*};
use icons::{IconKind, icon_widget, spinner_widget};
use ink::Ink;
use map::{CELL_H, CELL_W, MARGIN, MAX_ZOOM, MIN_ZOOM, Map, PAGE_H, PAGE_W, View};
use minimap::Minimap;
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    time::Instant,
};

const APP_CSS: &str = r#"
window.book-map-window {
    background-color: #1a1d23;
}

.floating-surface {
    background-color: rgba(20, 23, 29, 0.84);
    border: 1px solid rgba(255, 255, 255, 0.11);
    border-radius: 13px;
    box-shadow: 0 10px 30px rgba(0, 0, 0, 0.38), 0 1px 3px rgba(0, 0, 0, 0.28);
    transition: opacity 200ms ease;
}

.floating-surface.drawing-active {
    opacity: 0.15;
}

.doc-pill {
    min-height: 30px;
    padding: 4px 13px;
}

.doc-title {
    color: rgba(244, 246, 250, 0.92);
    font-size: 12.5px;
    font-weight: 600;
}

.doc-sep {
    color: rgba(244, 246, 250, 0.28);
    font-size: 12px;
}

.doc-pages {
    color: rgba(244, 246, 250, 0.62);
    font-size: 12px;
    font-weight: 500;
    font-feature-settings: "tnum";
}

.doc-spinner {
    color: rgba(244, 246, 250, 0.72);
    min-width: 13px;
    min-height: 13px;
}

.chrome-pill {
    padding: 4px 5px;
}

.dock {
    padding: 4px 5px;
}

.dock-sep {
    background-color: rgba(255, 255, 255, 0.11);
    min-width: 1px;
    min-height: 18px;
    margin-top: 5px;
    margin-bottom: 5px;
    margin-left: 4px;
    margin-right: 4px;
}

.mode-track {
    background-color: rgba(255, 255, 255, 0.055);
    border-radius: 9px;
    padding: 2px;
}

button.hud-btn {
    background: transparent;
    border: none;
    box-shadow: none;
    border-radius: 8px;
    min-width: 32px;
    min-height: 30px;
    padding: 0 6px;
    color: rgba(236, 240, 246, 0.80);
    transition: background-color 140ms ease, color 140ms ease, opacity 140ms ease;
}

button.hud-btn:hover {
    background-color: rgba(255, 255, 255, 0.10);
    color: rgba(255, 255, 255, 0.98);
}

button.hud-btn:active {
    background-color: rgba(255, 255, 255, 0.16);
}

button.hud-btn:disabled {
    opacity: 0.34;
    background: transparent;
}

button.hud-btn.mode-btn {
    min-width: 34px;
    min-height: 28px;
    border-radius: 7px;
}

button.hud-btn.mode-active {
    background-color: rgba(255, 255, 255, 0.15);
    color: rgba(255, 255, 255, 0.98);
}

button.hud-btn.pen-active {
    background-color: rgba(240, 51, 23, 0.24);
    color: #ff7a64;
    box-shadow: inset 0 0 0 1px rgba(240, 51, 23, 0.45);
}

button.hud-btn.pen-active:hover {
    background-color: rgba(240, 51, 23, 0.32);
    color: #ff917e;
}

button.hud-btn.stylus-live {
    background-color: rgba(240, 51, 23, 0.28);
    color: #ff8b76;
    box-shadow: inset 0 0 0 1px rgba(240, 51, 23, 0.52);
}

button.hud-btn.view-active {
    background-color: rgba(255, 255, 255, 0.13);
    color: rgba(255, 255, 255, 0.98);
}

button.hud-btn.zoom-readout {
    min-width: 48px;
    padding: 0 7px;
    font-size: 12px;
    font-weight: 500;
    font-feature-settings: "tnum";
    color: rgba(236, 240, 246, 0.86);
}

button.hud-btn.clear-btn:hover {
    background-color: rgba(240, 51, 23, 0.18);
    color: #ff8672;
}

.minimap-card {
    padding: 0;
}

windowcontrols button {
    background: transparent;
    border: none;
    box-shadow: none;
    min-width: 28px;
    min-height: 28px;
    border-radius: 8px;
    color: rgba(236, 240, 246, 0.78);
    margin: 0 1px;
    padding: 0;
}

windowcontrols button:hover {
    background-color: rgba(255, 255, 255, 0.12);
    color: rgba(255, 255, 255, 0.98);
}

windowcontrols button.close:hover {
    background-color: rgba(224, 62, 45, 0.78);
    color: #ffffff;
}
"#;

#[derive(Clone, Copy)]
struct CameraAnim {
    start: View,
    target: View,
    started: Instant,
    duration: f64,
}

impl CameraAnim {
    fn sample(&self, vw: f64, vh: f64) -> (View, bool) {
        let elapsed = self.started.elapsed().as_secs_f64();
        if elapsed >= self.duration || self.duration <= 0.0 {
            return (self.target, true);
        }
        let t = (elapsed / self.duration).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - t).powi(3);
        let (sx, sy) = self.start.world(vw / 2.0, vh / 2.0);
        let (tx, ty) = self.target.world(vw / 2.0, vh / 2.0);
        let z = (self.start.z.ln() + (self.target.z.ln() - self.start.z.ln()) * ease).exp();
        let cx = sx + (tx - sx) * ease;
        let cy = sy + (ty - sy) * ease;
        (View::centered_on(cx, cy, z, vw, vh), false)
    }
}

fn doc_title_from_path(path: &Path) -> String {
    path.file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Book Map".to_string())
}

fn make_icon_button(
    kind: IconKind,
    size: i32,
    tooltip: &str,
) -> (gtk::Button, gtk::DrawingArea, Rc<Cell<IconKind>>) {
    let btn = gtk::Button::new();
    btn.add_css_class("hud-btn");
    btn.set_focus_on_click(false);
    btn.set_tooltip_text(Some(tooltip));
    let (icon, state) = icon_widget(kind, size);
    btn.set_child(Some(&icon));
    (btn, icon, state)
}

fn make_separator() -> gtk::Box {
    let sep = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sep.add_css_class("dock-sep");
    sep
}

fn draw_page_numbers(cr: &cairo::Context, m: &Map, vw: f64, vh: f64) {
    let z = m.view.z;
    if z <= 0.0 {
        return;
    }
    let page_w = PAGE_W * z;
    let page_h = PAGE_H * z;
    if page_w < 110.0 {
        return;
    }
    let fade = ((page_w - 110.0) / 70.0).clamp(0.0, 1.0);
    let gutter_h = (CELL_H - PAGE_H) * z;
    let font_size = (9.5 + ((page_w - 110.0) / 110.0) * 2.0).clamp(9.5, 11.5);
    let gap = (gutter_h * 0.22).clamp(3.0, 8.0);
    let center = m.center_page(vw, vh);

    let _ = cr.save();
    cr.select_font_face(
        "sans-serif",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    cr.set_font_size(font_size);

    for page in 0..m.pdf.pages {
        let x = m.view.x + (MARGIN + (page % m.cols) as f64 * CELL_W) * z;
        let y = m.view.y + (MARGIN + (page / m.cols) as f64 * CELL_H) * z;
        if x >= vw || y >= vh || x + page_w <= 0.0 || y + page_h + 24.0 <= 0.0 {
            continue;
        }
        let label = format!("{}", page + 1);
        let Ok(ext) = cr.text_extents(&label) else {
            continue;
        };
        let alpha = if center == Some(page) {
            0.70 * fade
        } else {
            0.36 * fade
        };
        cr.set_source_rgba(0.92, 0.94, 0.98, alpha);
        let tx = x + (page_w - ext.width()) / 2.0 - ext.x_bearing();
        let ty = y + page_h + gap - ext.y_bearing();
        cr.move_to(tx, ty);
        let _ = cr.show_text(&label);
    }
    let _ = cr.restore();
}

fn main() {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect();
    if args.len() != 1
        || args[0]
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("pdf"))
    {
        if let Err(error) = desk::run(args) {
            eprintln!("机を開けませんでした。{error}");
            std::process::exit(1);
        }
        return;
    }
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("book-map FILE.pdf");
        std::process::exit(2)
    };
    let path_ref = Path::new(&path);
    let doc_name = doc_title_from_path(path_ref);
    let source = export::Source::new(path_ref).unwrap_or_else(|e| {
        eprintln!("PDFを開けませんでした。{e}");
        std::process::exit(1)
    });
    let renderer = pdf::Renderer::open(path_ref).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    let (store, ink) = store::Store::open(path_ref, renderer.pages).unwrap_or_else(|e| {
        eprintln!("ノートを開けませんでした。{e}");
        std::process::exit(1)
    });
    let store = Rc::new(RefCell::new(store));
    let ink = Rc::new(RefCell::new(ink));
    let model = Rc::new(RefCell::new(Map::new(renderer)));
    let app = gtk::Application::builder()
        .application_id("local.bookmap.Viewer")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        build_window(
            app,
            model.clone(),
            doc_name.clone(),
            source.clone(),
            store.clone(),
            ink.clone(),
        )
    });
    app.run_with_args::<&str>(&[]);
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(APP_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn build_window(
    app: &gtk::Application,
    m: Rc<RefCell<Map>>,
    doc_name: String,
    source: export::Source,
    store: Rc<RefCell<store::Store>>,
    ink: Rc<RefCell<Ink>>,
) {
    load_css();

    let win = gtk::ApplicationWindow::builder()
        .application(app)
        .title(&format!("{doc_name} — Book Map"))
        .default_width(1280)
        .default_height(850)
        .build();
    win.add_css_class("book-map-window");

    // Eliminate the default headerbar so the paper map fills 100% edge-to-edge.
    let empty_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    empty_titlebar.set_visible(false);
    win.set_titlebar(Some(&empty_titlebar));

    let overlay = gtk::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);

    let pic = gtk::Picture::new();
    pic.set_content_fit(gtk::ContentFit::Fill);
    pic.set_can_shrink(true);
    overlay.set_child(Some(&pic));

    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_cursor_from_name(Some("grab"));
    overlay.add_overlay(&area);

    let selected = Rc::new(RefCell::new(None::<annotations::Id>));
    let anim: Rc<Cell<Option<CameraAnim>>> = Rc::new(Cell::new(None));
    let mouse_draw = Rc::new(Cell::new(false));
    let space_pan = Rc::new(Cell::new(false));
    let panning = Rc::new(Cell::new(false));

    let trace_enabled = std::env::var_os("BOOK_MAP_TRACE").is_some();
    let frames = Rc::new(Cell::new(0_u32));
    area.set_draw_func(glib::clone!(
        #[strong]
        selected,
        #[strong]
        frames,
        #[strong]
        ink,
        #[strong]
        m,
        move |_, cr, width, height| {
            if trace_enabled {
                frames.set(frames.get() + 1);
            }
            let map_ref = m.borrow();
            draw_page_numbers(cr, &map_ref, width as f64, height as f64);
            if let Some(id) = selected.borrow().as_ref() {
                map_ref.outline(cr, id);
            }
            ink.borrow()
                .draw(cr, map_ref.view, width as f64, height as f64);
        }
    ));

    // --- Top-Left Floating Document Pill (also acts as window drag handle) ---
    let top_left_pill = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    top_left_pill.add_css_class("floating-surface");
    top_left_pill.add_css_class("doc-pill");

    let title_label = gtk::Label::new(Some(&doc_name));
    title_label.add_css_class("doc-title");
    title_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    title_label.set_max_width_chars(26);

    let sep_dot = gtk::Label::new(Some("·"));
    sep_dot.add_css_class("doc-sep");

    let total_pages = m.borrow().pdf.pages;
    let pages_label = gtk::Label::new(Some(&format!("{total_pages} ページ")));
    pages_label.add_css_class("doc-pages");

    let (loading_spinner, spinner_phase) = spinner_widget(13);
    loading_spinner.add_css_class("doc-spinner");

    let (warn_icon, _) = icon_widget(IconKind::Warn, 14);
    warn_icon.set_visible(false);
    warn_icon.set_tooltip_text(Some("一部のページを読み込めませんでした"));

    top_left_pill.append(&title_label);
    top_left_pill.append(&sep_dot);
    top_left_pill.append(&pages_label);
    top_left_pill.append(&loading_spinner);
    top_left_pill.append(&warn_icon);

    let top_left_handle = gtk::WindowHandle::new();
    top_left_handle.set_halign(gtk::Align::Start);
    top_left_handle.set_valign(gtk::Align::Start);
    top_left_handle.set_margin_start(16);
    top_left_handle.set_margin_top(14);
    top_left_handle.set_child(Some(&top_left_pill));
    overlay.add_overlay(&top_left_handle);

    // --- Top-Right Floating Chrome (Fullscreen + Desktop Window Controls) ---
    let top_right_pill = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    top_right_pill.add_css_class("floating-surface");
    top_right_pill.add_css_class("chrome-pill");
    top_right_pill.set_halign(gtk::Align::End);
    top_right_pill.set_valign(gtk::Align::Start);
    top_right_pill.set_margin_end(16);
    top_right_pill.set_margin_top(14);

    let (fs_btn, fs_icon, fs_icon_state) =
        make_icon_button(IconKind::FullscreenEnter, 17, "全画面表示（F11）");
    let win_controls = gtk::WindowControls::new(gtk::PackType::End);
    let win_controls_sep = make_separator();

    let sync_win_controls = glib::clone!(
        #[weak]
        win,
        #[weak]
        win_controls,
        #[weak]
        win_controls_sep,
        move || {
            let show = !win.is_fullscreen() && !win_controls.is_empty();
            win_controls.set_visible(show);
            win_controls_sep.set_visible(show);
        }
    );
    sync_win_controls();

    win_controls.connect_empty_notify(glib::clone!(
        #[strong]
        sync_win_controls,
        move |_| sync_win_controls()
    ));
    win.connect_fullscreened_notify(glib::clone!(
        #[weak]
        fs_btn,
        #[weak]
        fs_icon,
        #[strong]
        fs_icon_state,
        #[strong]
        sync_win_controls,
        move |w| {
            let is_fs = w.is_fullscreen();
            fs_icon_state.set(if is_fs {
                IconKind::FullscreenExit
            } else {
                IconKind::FullscreenEnter
            });
            fs_btn.set_tooltip_text(Some(if is_fs {
                "全画面表示を解除（F11）"
            } else {
                "全画面表示（F11）"
            }));
            fs_icon.queue_draw();
            sync_win_controls();
        }
    ));
    fs_btn.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |_| {
            if win.is_fullscreen() {
                win.unfullscreen();
            } else {
                win.fullscreen();
            }
        }
    ));

    top_right_pill.append(&fs_btn);
    top_right_pill.append(&win_controls_sep);
    top_right_pill.append(&win_controls);
    overlay.add_overlay(&top_right_pill);

    // --- Bottom-Center Floating Tool Dock ---
    let bottom_dock = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bottom_dock.add_css_class("floating-surface");
    bottom_dock.add_css_class("dock");
    bottom_dock.set_halign(gtk::Align::Center);
    bottom_dock.set_valign(gtk::Align::End);
    bottom_dock.set_margin_bottom(16);

    // Cluster 1: Segmented Input Mode [ Hand | Pen ]
    let mode_track = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    mode_track.add_css_class("mode-track");

    let (hand_btn, _, _) = make_icon_button(
        IconKind::Hand,
        17,
        "ドラッグで移動（手書き中はスペースを長押し）",
    );
    hand_btn.add_css_class("mode-btn");
    hand_btn.add_css_class("mode-active");

    let (pen_btn, _, _) =
        make_icon_button(IconKind::Pen, 17, "ノートに書く（PDFには書き出しません）");
    pen_btn.add_css_class("mode-btn");

    mode_track.append(&hand_btn);
    mode_track.append(&pen_btn);
    let pdf_btn = gtk::Button::with_label("PDF");
    pdf_btn.add_css_class("hud-btn");
    pdf_btn.add_css_class("mode-btn");
    pdf_btn.set_focus_on_click(false);
    pdf_btn.set_tooltip_text(Some("PDFペンでページに書く"));
    mode_track.append(&pdf_btn);
    bottom_dock.append(&mode_track);
    bottom_dock.append(&make_separator());

    let (undo_btn, _, _) = make_icon_button(IconKind::Undo, 17, "元に戻す（Ctrl+Z）");
    undo_btn.set_sensitive(false);

    let (redo_btn, _, _) = make_icon_button(IconKind::Redo, 17, "やり直す（Ctrl+Shift+Z）");
    redo_btn.set_sensitive(false);

    let (clear_btn, _, _) = make_icon_button(IconKind::ClearInk, 17, "ノートの手書きをすべて消す");
    clear_btn.add_css_class("clear-btn");
    clear_btn.set_sensitive(false);

    let ink_extra_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    ink_extra_box.append(&redo_btn);
    ink_extra_box.append(&clear_btn);

    let ink_extra_revealer = gtk::Revealer::new();
    ink_extra_revealer.set_transition_type(gtk::RevealerTransitionType::SlideRight);
    ink_extra_revealer.set_transition_duration(180);
    ink_extra_revealer.set_reveal_child(false);
    ink_extra_revealer.set_child(Some(&ink_extra_box));

    bottom_dock.append(&undo_btn);
    bottom_dock.append(&ink_extra_revealer);
    bottom_dock.append(&make_separator());

    // Cluster 3: View & Navigation [ − | 100% | + | ⊞ ]
    let (zoom_out_btn, _, _) = make_icon_button(IconKind::ZoomOut, 16, "縮小（-）");

    let zoom_readout_btn = gtk::Button::with_label("100%");
    zoom_readout_btn.add_css_class("hud-btn");
    zoom_readout_btn.add_css_class("zoom-readout");
    zoom_readout_btn.set_focus_on_click(false);
    zoom_readout_btn.set_tooltip_text(Some("等倍で表示（1）"));

    let (zoom_in_btn, _, _) = make_icon_button(IconKind::ZoomIn, 16, "拡大（+）");
    let (fit_btn, _, _) = make_icon_button(IconKind::Overview, 18, "全体を表示（0）");

    bottom_dock.append(&zoom_out_btn);
    bottom_dock.append(&zoom_readout_btn);
    bottom_dock.append(&zoom_in_btn);
    bottom_dock.append(&fit_btn);
    bottom_dock.append(&make_separator());
    let (export_btn, _, _) = make_icon_button(IconKind::Export, 17, "PDFを書き出す");
    bottom_dock.append(&export_btn);
    export::attach(&export_btn, &win, ink.clone(), source);

    overlay.add_overlay(&bottom_dock);

    // --- Bottom-Right Contextual Spatial Minimap ---
    let minimap = Rc::new(Minimap::new(
        m.clone(),
        ink.clone(),
        glib::clone!(
            #[strong]
            m,
            #[strong]
            anim,
            #[weak]
            area,
            move |wx, wy| {
                anim.set(None);
                let mut s = m.borrow_mut();
                let vw = area.width() as f64;
                let vh = area.height() as f64;
                if vw > 0.0 && vh > 0.0 && s.view.z > 0.0 {
                    s.view = View::centered_on(wx, wy, s.view.z, vw, vh);
                    s.dirty = true;
                }
            }
        ),
    ));
    overlay.add_overlay(&minimap.revealer);

    win.set_child(Some(&overlay));

    // --- Shared Helpers ---
    let update_cursor = glib::clone!(
        #[strong]
        mouse_draw,
        #[strong]
        space_pan,
        #[strong]
        panning,
        #[weak]
        area,
        move || {
            let name = if panning.get() {
                "grabbing"
            } else if space_pan.get() || !mouse_draw.get() {
                "grab"
            } else {
                "crosshair"
            };
            area.set_cursor_from_name(Some(name));
        }
    );

    let set_mouse_draw = glib::clone!(
        #[strong]
        mouse_draw,
        #[strong]
        update_cursor,
        #[weak]
        hand_btn,
        #[weak]
        pen_btn,
        #[weak]
        pdf_btn,
        #[strong]
        ink,
        move |draw_mode: bool| {
            ink.borrow_mut().pdf_mode = false;
            pdf_btn.remove_css_class("pen-active");
            mouse_draw.set(draw_mode);
            if draw_mode {
                hand_btn.remove_css_class("mode-active");
                pen_btn.add_css_class("pen-active");
            } else {
                pen_btn.remove_css_class("pen-active");
                hand_btn.add_css_class("mode-active");
            }
            update_cursor();
        }
    );

    let failure = gtk::Label::new(Some(
        "ノートを保存できません。空き容量と書き込み権限を確認してください。",
    ));
    failure.add_css_class("floating-surface");
    failure.set_halign(gtk::Align::Center);
    failure.set_valign(gtk::Align::Start);
    failure.set_margin_top(64);
    failure.set_visible(false);
    overlay.add_overlay(&failure);
    let save = glib::clone!(
        #[strong]
        store,
        #[strong]
        ink,
        #[weak]
        failure,
        #[upgrade_or]
        false,
        move || {
            let result = store.borrow_mut().save(&mut ink.borrow_mut());
            failure.set_visible(result.is_err());
            if let Err(e) = result {
                eprintln!("保存失敗: {e}");
                return false;
            }
            true
        }
    );
    win.connect_close_request(glib::clone!(
        #[strong]
        save,
        #[strong]
        ink,
        move |_| {
            ink.borrow_mut().end_stroke();
            if save() {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        }
    ));
    let sync_ink_ui = glib::clone!(
        #[strong]
        m,
        #[strong]
        ink,
        #[strong]
        minimap,
        #[weak]
        undo_btn,
        #[weak]
        redo_btn,
        #[weak]
        clear_btn,
        #[weak]
        ink_extra_revealer,
        move || {
            save();
            let i = ink.borrow();
            m.borrow_mut().set_hidden(&i.hidden);
            let can_undo = i.can_undo();
            let can_redo = i.can_redo();
            let has_strokes = i.has_strokes();
            undo_btn.set_sensitive(can_undo);
            redo_btn.set_sensitive(can_redo);
            clear_btn.set_sensitive(has_strokes);
            let show_extra = has_strokes || can_redo;
            if ink_extra_revealer.reveals_child() != show_extra {
                ink_extra_revealer.set_reveal_child(show_extra);
            }
            minimap.queue_draw();
        }
    );

    sync_ink_ui();
    let menu = gtk::Popover::new();
    menu.set_parent(&area);
    let hide = gtk::Button::with_label("この注釈を非表示にする");
    menu.set_child(Some(&hide));
    menu.connect_closed(glib::clone!(
        #[strong]
        selected,
        #[weak]
        area,
        move |_| {
            selected.borrow_mut().take();
            area.queue_draw();
        }
    ));
    area.connect_unrealize(glib::clone!(
        #[weak]
        menu,
        move |_| menu.unparent()
    ));
    hide.connect_clicked(glib::clone!(
        #[strong]
        selected,
        #[strong]
        ink,
        #[strong]
        sync_ink_ui,
        #[weak]
        menu,
        move |_| {
            if let Some(id) = selected.borrow_mut().take() {
                ink.borrow_mut().hide(id);
                sync_ink_ui();
            }
            menu.popdown();
        }
    ));
    let context = gtk::GestureClick::new();
    context.set_button(3);
    context.connect_pressed(glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        #[weak]
        area,
        #[weak]
        menu,
        move |g, _, x, y| {
            let id = m.borrow().annotation_at(x, y);
            if id.is_some() {
                g.set_state(gtk::EventSequenceState::Claimed);
                anim.set(None);
                selected.replace(id);
                menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                menu.popup();
                area.queue_draw();
            }
        }
    ));
    area.add_controller(context);
    let is_drawing_active = Rc::new(Cell::new(false));
    let set_drawing_focus = glib::clone!(
        #[strong]
        is_drawing_active,
        #[strong]
        minimap,
        #[weak]
        top_left_pill,
        #[weak]
        top_left_handle,
        #[weak]
        top_right_pill,
        #[weak]
        bottom_dock,
        move |active: bool| {
            if is_drawing_active.replace(active) == active {
                return;
            }
            let interactive = !active;
            top_left_handle.set_can_target(interactive);
            top_right_pill.set_can_target(interactive);
            bottom_dock.set_can_target(interactive);
            let minimap_shown = minimap.revealer.reveals_child();
            minimap.set_visible_state(minimap_shown, interactive);

            if active {
                top_left_pill.add_css_class("drawing-active");
                top_right_pill.add_css_class("drawing-active");
                bottom_dock.add_css_class("drawing-active");
                if let Some(card) = minimap.revealer.child() {
                    card.add_css_class("drawing-active");
                }
            } else {
                top_left_pill.remove_css_class("drawing-active");
                top_right_pill.remove_css_class("drawing-active");
                bottom_dock.remove_css_class("drawing-active");
                if let Some(card) = minimap.revealer.child() {
                    card.remove_css_class("drawing-active");
                }
            }
        }
    );

    let animate_to = glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        move |target: View, duration: f64| {
            let start = m.borrow().view;
            if start.z <= 0.0 || target.z <= 0.0 {
                let mut s = m.borrow_mut();
                s.view = target;
                s.dirty = true;
                anim.set(None);
                return;
            }
            anim.set(Some(CameraAnim {
                start,
                target,
                started: Instant::now(),
                duration,
            }));
        }
    );

    let zoom_step = glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        #[strong]
        animate_to,
        #[weak]
        area,
        move |factor: f64| {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            let mut target = anim
                .get()
                .map(|a| a.target)
                .unwrap_or_else(|| m.borrow().view);
            if target.z <= 0.0 {
                return;
            }
            target.zoom(vw / 2.0, vh / 2.0, factor);
            animate_to(target, 0.17);
        }
    );

    let trigger_fit = glib::clone!(
        #[strong]
        m,
        #[strong]
        animate_to,
        #[weak]
        area,
        move || {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            let target = m.borrow().fit_view(vw, vh);
            animate_to(target, 0.24);
        }
    );

    let trigger_actual_size = glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        #[strong]
        animate_to,
        #[weak]
        area,
        move || {
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            let base = anim
                .get()
                .map(|a| a.target)
                .unwrap_or_else(|| m.borrow().view);
            if base.z <= 0.0 {
                return;
            }
            let (wx, wy) = base.world(vw / 2.0, vh / 2.0);
            let target = View::centered_on(wx, wy, 1.0_f64.clamp(MIN_ZOOM, MAX_ZOOM), vw, vh);
            animate_to(target, 0.22);
        }
    );

    let trigger_undo = glib::clone!(
        #[strong]
        ink,
        #[strong]
        sync_ink_ui,
        #[weak]
        area,
        move || {
            if ink.borrow_mut().undo() {
                area.queue_draw();
                sync_ink_ui();
            }
        }
    );

    let trigger_redo = glib::clone!(
        #[strong]
        ink,
        #[strong]
        sync_ink_ui,
        #[weak]
        area,
        move || {
            if ink.borrow_mut().redo() {
                area.queue_draw();
                sync_ink_ui();
            }
        }
    );

    let trigger_clear = glib::clone!(
        #[strong]
        ink,
        #[strong]
        sync_ink_ui,
        #[weak]
        area,
        move || {
            if ink.borrow_mut().clear_all() {
                area.queue_draw();
                sync_ink_ui();
            }
        }
    );

    // --- Button Wiring ---
    hand_btn.connect_clicked(glib::clone!(
        #[strong]
        set_mouse_draw,
        move |_| set_mouse_draw(false)
    ));
    pen_btn.connect_clicked(glib::clone!(
        #[strong]
        set_mouse_draw,
        move |_| set_mouse_draw(true)
    ));
    pdf_btn.connect_clicked(glib::clone!(
        #[strong]
        set_mouse_draw,
        #[weak]
        pen_btn,
        #[strong]
        ink,
        move |b| {
            set_mouse_draw(true);
            pen_btn.remove_css_class("pen-active");
            b.add_css_class("pen-active");
            ink.borrow_mut().pdf_mode = true;
        }
    ));
    undo_btn.connect_clicked(glib::clone!(
        #[strong]
        trigger_undo,
        move |_| trigger_undo()
    ));
    redo_btn.connect_clicked(glib::clone!(
        #[strong]
        trigger_redo,
        move |_| trigger_redo()
    ));
    clear_btn.connect_clicked(glib::clone!(
        #[strong]
        trigger_clear,
        move |_| trigger_clear()
    ));
    zoom_out_btn.connect_clicked(glib::clone!(
        #[strong]
        zoom_step,
        move |_| zoom_step(0.7)
    ));
    zoom_in_btn.connect_clicked(glib::clone!(
        #[strong]
        zoom_step,
        move |_| zoom_step(1.0 / 0.7)
    ));
    zoom_readout_btn.connect_clicked(glib::clone!(
        #[strong]
        trigger_actual_size,
        move |_| trigger_actual_size()
    ));
    fit_btn.connect_clicked(glib::clone!(
        #[strong]
        trigger_fit,
        move |_| trigger_fit()
    ));

    // --- Canvas Input Controllers (preserving praised zoom, pan, stylus & pressure feel) ---
    let pointer = Rc::new(Cell::new((0., 0.)));
    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion(glib::clone!(
        #[strong]
        pointer,
        move |_, x, y| pointer.set((x, y))
    ));
    area.add_controller(motion);

    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        move |_, _, dy| {
            anim.set(None);
            let (x, y) = pointer.get();
            let mut s = m.borrow_mut();
            s.view.zoom(x, y, (-dy * 0.22).exp());
            s.dirty = true;
            glib::Propagation::Stop
        }
    ));
    area.add_controller(scroll);

    // Stylus: always writes immediately with full pressure & backlog sampling
    let pen = gtk::GestureStylus::new();
    pen.set_stylus_only(true);
    pen.connect_down(glib::clone!(
        #[strong]
        ink,
        #[strong]
        m,
        #[strong]
        set_drawing_focus,
        #[weak]
        area,
        #[weak]
        pen_btn,
        move |g, x, y| {
            pen_btn.add_css_class("stylus-live");
            set_drawing_focus(true);
            ink.borrow_mut()
                .begin_stroke(&m.borrow(), x, y, g.axis(gdk::AxisUse::Pressure));
            area.queue_draw();
        }
    ));
    pen.connect_motion(glib::clone!(
        #[strong]
        ink,
        #[strong]
        m,
        #[weak]
        area,
        move |g, x, y| {
            let mut i = ink.borrow_mut();
            let v = m.borrow().view;
            for e in g.backlog().unwrap_or_default() {
                let a = e.axes();
                i.push(
                    v,
                    a[1],
                    a[2],
                    e.flags().contains(gdk::AxisFlags::PRESSURE).then_some(a[5]),
                );
            }
            i.push(v, x, y, g.axis(gdk::AxisUse::Pressure));
            area.queue_draw();
        }
    ));

    pen.connect_up(glib::clone!(
        #[strong]
        ink,
        #[strong]
        sync_ink_ui,
        #[strong]
        set_drawing_focus,
        #[weak]
        pen_btn,
        move |_, _, _| {
            {
                let mut i = ink.borrow_mut();
                if trace_enabled {
                    if let Some(stroke) = i.strokes.last() {
                        let (lo, hi) = stroke
                            .points
                            .iter()
                            .fold((1.0_f64, 0.0_f64), |(lo, hi), t| (lo.min(t.2), hi.max(t.2)));
                        eprintln!(
                            "stylus samples={} pressure={:?} range={lo:.3}..{hi:.3}",
                            stroke.points.len(),
                            i.pressure
                        );
                    }
                }
                i.end_stroke();
            }
            pen_btn.remove_css_class("stylus-live");
            set_drawing_focus(false);
            sync_ink_ui();
        }
    ));
    area.add_controller(pen);

    // Mouse drag: pans in Hand mode / middle-button / Space; draws in Mouse-Draw mode
    let drag = gtk::GestureDrag::new();
    drag.set_button(0);
    let origin = Rc::new(Cell::new((0., 0., false)));
    drag.connect_drag_begin(glib::clone!(
        #[strong]
        origin,
        #[strong]
        ink,
        #[strong]
        m,
        #[strong]
        anim,
        #[strong]
        mouse_draw,
        #[strong]
        space_pan,
        #[strong]
        panning,
        #[strong]
        update_cursor,
        #[strong]
        set_drawing_focus,
        #[weak]
        area,
        move |g, x, y| {
            if g.current_button() == 3 || g.current_event().and_then(|e| e.device_tool()).is_some()
            {
                g.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let v = m.borrow().view;
            let draw = mouse_draw.get() && !space_pan.get() && g.current_button() == 1;
            if draw {
                origin.set((x, y, true));
                set_drawing_focus(true);
                ink.borrow_mut().begin_stroke(&m.borrow(), x, y, None);
                area.queue_draw();
            } else {
                anim.set(None);
                origin.set((v.x, v.y, false));
                panning.set(true);
                update_cursor();
            }
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[strong]
        origin,
        #[strong]
        ink,
        #[strong]
        m,
        #[weak]
        area,
        move |_, dx, dy| {
            let (x, y, draw) = origin.get();
            let mut s = m.borrow_mut();
            if draw {
                ink.borrow_mut().push(s.view, x + dx, y + dy, None);
                area.queue_draw();
            } else {
                s.view.x = x + dx;
                s.view.y = y + dy;
                s.dirty = true;
            }
        }
    ));
    drag.connect_drag_end(glib::clone!(
        #[strong]
        origin,
        #[strong]
        ink,
        #[strong]
        panning,
        #[strong]
        update_cursor,
        #[strong]
        sync_ink_ui,
        #[strong]
        set_drawing_focus,
        move |_, _, _| {
            let (_, _, draw) = origin.get();
            if draw {
                ink.borrow_mut().end_stroke();
                set_drawing_focus(false);
                sync_ink_ui();
            } else {
                panning.set(false);
                update_cursor();
            }
        }
    ));
    area.add_controller(drag);

    // Double-click on a page in Hand mode smoothly focuses that page (or returns to overview)
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_released(glib::clone!(
        #[strong]
        m,
        #[strong]
        mouse_draw,
        #[strong]
        space_pan,
        #[strong]
        animate_to,
        #[weak]
        area,
        move |g, n_press, x, y| {
            if n_press != 2
                || mouse_draw.get()
                || space_pan.get()
                || g.current_event().and_then(|e| e.device_tool()).is_some()
            {
                return;
            }
            let vw = area.width() as f64;
            let vh = area.height() as f64;
            if vw <= 0.0 || vh <= 0.0 {
                return;
            }
            let target = {
                let s = m.borrow();
                if s.view.z <= 0.0 {
                    return;
                }
                let (wx, wy) = s.view.world(x, y);
                let Some(page) = s
                    .page_at_world(wx, wy)
                    .or_else(|| s.page_cell_at_world(wx, wy))
                else {
                    return;
                };
                let focus = s.page_focus_view(page, vw, vh);
                let already_focused =
                    (s.view.z / focus.z - 1.0).abs() < 0.22 && s.center_page(vw, vh) == Some(page);
                if already_focused {
                    s.fit_view(vw, vh)
                } else {
                    focus
                }
            };
            animate_to(target, 0.25);
        }
    ));
    area.add_controller(click);

    // --- Keyboard Shortcuts ---
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[strong]
        m,
        #[strong]
        anim,
        #[strong]
        mouse_draw,
        #[strong]
        space_pan,
        #[strong]
        update_cursor,
        #[strong]
        set_mouse_draw,
        #[strong]
        trigger_undo,
        #[strong]
        trigger_redo,
        #[strong]
        trigger_fit,
        #[strong]
        trigger_actual_size,
        #[strong]
        zoom_step,
        #[weak]
        win,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, k, _, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            if ctrl {
                match k {
                    gdk::Key::z | gdk::Key::Z => {
                        if shift {
                            trigger_redo();
                        } else {
                            trigger_undo();
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::y | gdk::Key::Y => {
                        trigger_redo();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_0 => {
                        trigger_fit();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::_1 => {
                        trigger_actual_size();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                        zoom_step(1.0 / 0.7);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::minus | gdk::Key::KP_Subtract => {
                        zoom_step(0.7);
                        return glib::Propagation::Stop;
                    }
                    _ => return glib::Propagation::Proceed,
                }
            }
            match k {
                gdk::Key::_0 => trigger_fit(),
                gdk::Key::_1 => trigger_actual_size(),
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => zoom_step(1.0 / 0.7),
                gdk::Key::minus | gdk::Key::KP_Subtract => zoom_step(0.7),
                gdk::Key::F11 => {
                    if win.is_fullscreen() {
                        win.unfullscreen();
                    } else {
                        win.fullscreen();
                    }
                }
                gdk::Key::Escape => {
                    if win.is_fullscreen() {
                        win.unfullscreen();
                    } else if mouse_draw.get() {
                        set_mouse_draw(false);
                    } else {
                        return glib::Propagation::Proceed;
                    }
                }
                gdk::Key::space => {
                    if !space_pan.get() {
                        space_pan.set(true);
                        update_cursor();
                    }
                }
                gdk::Key::Left | gdk::Key::Right | gdk::Key::Up | gdk::Key::Down => {
                    anim.set(None);
                    let step = 96.0;
                    let mut s = m.borrow_mut();
                    match k {
                        gdk::Key::Left => s.view.x += step,
                        gdk::Key::Right => s.view.x -= step,
                        gdk::Key::Up => s.view.y += step,
                        gdk::Key::Down => s.view.y -= step,
                        _ => {}
                    }
                    s.dirty = true;
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    keys.connect_key_released(glib::clone!(
        #[strong]
        space_pan,
        #[strong]
        update_cursor,
        move |_, k, _, _| {
            if k == gdk::Key::space && space_pan.get() {
                space_pan.set(false);
                update_cursor();
            }
        }
    ));
    win.add_controller(keys);

    // --- Tick Loop (GPU Tile Refresh, Smooth Camera Transitions & Quiet HUD Sync) ---
    let last_zoom_text = RefCell::new(String::new());
    let last_pages_text = RefCell::new(String::new());
    let last_fitted = Cell::new(false);
    let last_ink_ver = Cell::new(0_u64);
    let pending_since: Cell<Option<Instant>> = Cell::new(None);
    let last_failed = Cell::new(false);

    let last_trace = Cell::new(Instant::now());
    pic.add_tick_callback(glib::clone!(
        #[strong]
        m,
        #[strong]
        ink,
        #[strong]
        anim,
        #[strong]
        minimap,
        #[strong]
        is_drawing_active,
        #[strong]
        spinner_phase,
        #[weak]
        area,
        #[weak]
        pages_label,
        #[weak]
        loading_spinner,
        #[weak]
        warn_icon,
        #[weak]
        zoom_readout_btn,
        #[weak]
        fit_btn,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |p, _| {
            if trace_enabled && last_trace.get().elapsed().as_secs_f64() >= 1.0 {
                let dt = last_trace.replace(Instant::now()).elapsed().as_secs_f64();
                let n = frames.replace(0);
                if n > 0 {
                    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
                    let rss = status
                        .lines()
                        .find(|s| s.starts_with("VmRSS:"))
                        .unwrap_or("");
                    eprintln!("canvas_fps={:.1} {rss}", n as f64 / dt);
                }
            }
            let vw = p.width() as f64;
            let vh = p.height() as f64;

            if let Some(a) = anim.get() {
                if vw > 0.0 && vh > 0.0 {
                    let (v, done) = a.sample(vw, vh);
                    {
                        let mut s = m.borrow_mut();
                        s.view = v;
                        s.dirty = true;
                    }
                    if done {
                        anim.set(None);
                    }
                }
            }

            let updated = {
                let mut s = m.borrow_mut();
                s.update(p)
            };

            let ink_ver = ink.borrow().version();
            let ink_changed = last_ink_ver.replace(ink_ver) != ink_ver;

            if updated {
                area.queue_draw();
            }
            if updated || ink_changed {
                let s = m.borrow();
                if vw > 0.0 && vh > 0.0 && s.view.z > 0.0 {
                    // Zoom readout (tabular percentage)
                    let pct = (s.view.z * 100.0).round() as i32;
                    let zoom_str = if pct < 10 {
                        format!("{:.1}%", s.view.z * 100.0)
                    } else {
                        format!("{pct}%")
                    };
                    if *last_zoom_text.borrow() != zoom_str {
                        zoom_readout_btn.set_label(&zoom_str);
                        *last_zoom_text.borrow_mut() = zoom_str;
                    }

                    // Spatial page position in top-left pill
                    let page_w = PAGE_W * s.view.z;
                    let pages_str = if page_w >= 110.0 {
                        if let Some(cp) = s.center_page(vw, vh) {
                            format!("{} / {} ページ", cp + 1, s.pdf.pages)
                        } else {
                            format!("{} ページ", s.pdf.pages)
                        }
                    } else {
                        format!("{} ページ", s.pdf.pages)
                    };
                    if *last_pages_text.borrow() != pages_str {
                        pages_label.set_text(&pages_str);
                        *last_pages_text.borrow_mut() = pages_str;
                    }

                    // Overview button active state
                    let fitted = s.is_fitted(vw, vh);
                    if last_fitted.replace(fitted) != fitted {
                        if fitted {
                            fit_btn.add_css_class("view-active");
                        } else {
                            fit_btn.remove_css_class("view-active");
                        }
                    }

                    // Minimap auto-show when zoomed into the book
                    let show_minimap =
                        s.pdf.pages > 1 && vw >= 680.0 && s.visible_fraction(vw, vh) < 0.82;
                    minimap.set_visible_state(show_minimap, !is_drawing_active.get());
                    minimap.queue_draw();
                }

                // Quiet failure indicator only if a render failure occurs
                let has_failed = s.failures() > 0;
                if last_failed.replace(has_failed) != has_failed {
                    warn_icon.set_visible(has_failed);
                }
            }

            // Debounced quiet loading indicator (avoids flicker on fast cache hits)
            let missing = m.borrow().missing;
            if missing > 0 {
                let since = match pending_since.get() {
                    Some(t) => t,
                    None => {
                        let now = Instant::now();
                        pending_since.set(Some(now));
                        now
                    }
                };
                let elapsed = since.elapsed().as_secs_f64();
                if elapsed >= 0.18 {
                    if !loading_spinner.is_visible() {
                        loading_spinner.set_visible(true);
                    }
                    spinner_phase.set((elapsed * 6.2) % std::f64::consts::TAU);
                    loading_spinner.queue_draw();
                }
            } else {
                pending_since.set(None);
                if loading_spinner.is_visible() {
                    loading_spinner.set_visible(false);
                }
            }

            glib::ControlFlow::Continue
        }
    ));

    win.present();
    if trace_enabled {
        if let Some(r) = win.renderer() {
            eprintln!("renderer={}", r.type_().name());
        }
    }
}
