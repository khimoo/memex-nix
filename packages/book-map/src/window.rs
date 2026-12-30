use crate::{
    desk::{Desk, Hit, Opened, Tool, title},
    export,
    icons::{IconKind, icon_widget},
    minimap::Minimap,
    place::{FOLDER_DESK, take_desk},
};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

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
            return show(app, desk, files);
        }
        let (app, root, failed) = (app.clone(), root.clone(), failed.clone());
        // Without a window or a hold, the application ends before the future starts.
        let hold = app.hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            match choose(&root).await {
                Ok(Some(desk)) => show(&app, desk, files),
                Ok(None) => {}
                Err(e) => *failed.borrow_mut() = Some(e.to_string()),
            }
        });
    });
    app.run_with_args::<&str>(&[]);
    failure.take().map_or(Ok(()), Err)
}

fn button(kind: IconKind, tip: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .css_classes(["hud-btn"])
        .focus_on_click(false)
        .tooltip_text(tip)
        .build();
    button.set_child(Some(&icon_widget(kind, 17).0));
    button
}
fn separator() -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
    line.add_css_class("dock-sep");
    line
}
fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class)
    } else {
        widget.remove_css_class(class)
    }
}

fn show(app: &gtk::Application, opened: Opened, files: Vec<PathBuf>) {
    let css = gtk::CssProvider::new();
    css.load_from_data(include_str!("style.css"));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    let folder = opened.place.folder.as_ref().and_then(|f| f.file_name());
    let name = folder.map_or_else(|| title(&opened.file), |n| n.to_string_lossy().into_owned());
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

    let pic = gtk::Picture::builder()
        .content_fit(gtk::ContentFit::Fill)
        .can_shrink(true)
        .build();
    let area = gtk::DrawingArea::builder().has_tooltip(true).build();
    let overlay = gtk::Overlay::builder().child(&pic).build();
    overlay.add_overlay(&area);
    win.set_child(Some(&overlay));
    let data = glib::user_data_dir().join("book-map");
    let desk = Rc::new(RefCell::new(Desk::new(opened, data, pic.pango_context())));
    let trace = std::env::var_os("BOOK_MAP_TRACE").is_some();
    area.set_draw_func(glib::clone!(
        #[strong]
        desk,
        move |_, c, _, _| desk.borrow().draw_overlay(c)
    ));

    let notice = gtk::Label::builder()
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Start)
        .margin_top(16)
        .css_classes(["floating-surface", "doc-pill", "doc-title"])
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(80)
        .visible(false)
        .build();
    overlay.add_overlay(&notice);

    // --- Dock ---
    let dock = gtk::Box::builder()
        .spacing(2)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .margin_bottom(16)
        .css_classes(["floating-surface", "dock"])
        .build();
    let modes = gtk::Box::builder()
        .spacing(2)
        .css_classes(["mode-track"])
        .build();
    let hand = button(
        IconKind::Hand,
        "ドラッグで移動（手書き中はスペースを長押し）",
    );
    let pen = button(IconKind::Pen, "机や資料に書く（PDFには書き出しません）");
    let pdf = gtk::Button::builder()
        .label("PDF")
        .css_classes(["hud-btn"])
        .focus_on_click(false)
        .tooltip_text("PDFペンでページに書く（書き出しに入ります）")
        .build();
    for b in [&hand, &pen, &pdf] {
        b.add_css_class("mode-btn");
        modes.append(b);
    }
    let undo = button(IconKind::Undo, "元に戻す（Ctrl+Z）");
    let redo = button(IconKind::Redo, "やり直す（Ctrl+Shift+Z）");
    let zoom_out = button(IconKind::ZoomOut, "縮小（-）");
    let zoom = gtk::Button::builder()
        .css_classes(["hud-btn", "zoom-readout"])
        .focus_on_click(false)
        .tooltip_text("等倍で表示（1）")
        .build();
    let zoom_in = button(IconKind::ZoomIn, "拡大（+）");
    let fit = button(IconKind::Overview, "机全体を表示（0）");
    let add = button(IconKind::Add, "資料を並べる（Ctrl+O）");
    let full = button(IconKind::FullscreenEnter, "全画面（F11）");
    dock.append(&modes);
    dock.append(&separator());
    dock.append(&undo);
    dock.append(&redo);
    dock.append(&separator());
    for b in [&zoom_out, &zoom, &zoom_in, &fit] {
        dock.append(b);
    }
    dock.append(&separator());
    dock.append(&add);
    dock.append(&full);
    overlay.add_overlay(&dock);
    let minimap = Minimap::new(desk.clone());
    overlay.add_overlay(&minimap.revealer);

    let tool = Rc::new(Cell::new(Tool::Hand));
    let space = Rc::new(Cell::new(false));
    let pointer = Rc::new(Cell::new((0., 0.)));
    let set_cursor = Rc::new(glib::clone!(
        #[strong]
        desk,
        #[strong]
        tool,
        #[strong]
        space,
        #[strong]
        pointer,
        #[weak]
        area,
        move || {
            let d = desk.borrow();
            let (x, y) = pointer.get();
            let name = if d.panning() {
                "grabbing"
            } else if space.get() {
                "grab"
            } else {
                match d.hit(x, y) {
                    Hit::Button(..) | Hit::Slider(_) => "pointer",
                    Hit::Preview | Hit::Title(_) => "grab",
                    _ if tool.get() == Tool::Hand => "grab",
                    _ => "crosshair",
                }
            };
            area.set_cursor_from_name(Some(name));
        }
    ));
    let set_tool = Rc::new(glib::clone!(
        #[strong]
        tool,
        #[strong]
        set_cursor,
        #[weak]
        hand,
        #[weak]
        pen,
        #[weak]
        pdf,
        move |t: Tool| {
            tool.set(t);
            set_class(&hand, "mode-active", t == Tool::Hand);
            set_class(&pen, "pen-active", t == Tool::Note);
            set_class(&pdf, "pen-active", t == Tool::Pdf);
            set_cursor();
        }
    ));
    set_tool(Tool::Hand);
    for (b, t) in [(&hand, Tool::Hand), (&pen, Tool::Note), (&pdf, Tool::Pdf)] {
        let set_tool = set_tool.clone();
        b.connect_clicked(move |_| set_tool(t));
    }
    let on_click = |b: &gtk::Button, f: fn(&mut Desk)| {
        let desk = desk.clone();
        b.connect_clicked(move |_| f(&mut desk.borrow_mut()));
    };
    on_click(&undo, Desk::undo);
    on_click(&redo, Desk::redo);
    on_click(&zoom_out, |d| d.zoom_step(0.7));
    on_click(&zoom_in, |d| d.zoom_step(1. / 0.7));
    on_click(&zoom, Desk::actual_size);
    on_click(&fit, Desk::fit);
    full.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |_| win.set_fullscreened(!win.is_fullscreen())
    ));
    win.connect_fullscreened_notify(glib::clone!(
        #[weak]
        full,
        move |w| {
            let kind = match w.is_fullscreen() {
                true => IconKind::FullscreenExit,
                false => IconKind::FullscreenEnter,
            };
            full.set_child(Some(&icon_widget(kind, 17).0));
        }
    ));
    add.connect_clicked(glib::clone!(
        #[strong]
        desk,
        #[weak]
        win,
        move |_| {
            let folder = {
                let place = &desk.borrow().place;
                gio::File::for_path(place.folder.as_ref().unwrap_or(&place.library))
            };
            let chooser = gtk::FileDialog::builder()
                .title("資料を並べる")
                .initial_folder(&folder)
                .build();
            let desk = desk.clone();
            chooser.open_multiple(Some(&win), None::<&gio::Cancellable>, move |r| {
                let files = r.iter().flat_map(|l| l.iter::<gio::File>().flatten());
                for path in files.filter_map(|f| f.path()) {
                    desk.borrow_mut().add(path, None)
                }
            });
        }
    ));

    // --- Pointer ---
    let motion = gtk::EventControllerMotion::new();
    let hover = glib::clone!(
        #[strong]
        pointer,
        #[strong]
        set_cursor,
        move |_: &gtk::EventControllerMotion, x: f64, y: f64| {
            pointer.set((x, y));
            set_cursor();
        }
    );
    motion.connect_enter(hover.clone());
    motion.connect_motion(hover);
    area.add_controller(motion);
    area.connect_query_tooltip(glib::clone!(
        #[strong]
        desk,
        move |_, x, y, _, tip| {
            let hint = desk.borrow().hint(x as f64, y as f64);
            tip.set_text(hint.as_deref());
            hint.is_some()
        }
    ));
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    scroll.connect_scroll(glib::clone!(
        #[strong]
        desk,
        #[strong]
        pointer,
        move |e, _, dy| {
            let (x, y) = pointer.get();
            let ctrl = e
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            desk.borrow_mut().wheel(x, y, dy, ctrl);
            glib::Propagation::Stop
        }
    ));
    area.add_controller(scroll);
    let release = Rc::new(glib::clone!(
        #[strong]
        desk,
        #[strong]
        set_cursor,
        #[weak]
        area,
        #[weak]
        win,
        move |x: f64, y: f64| {
            let card = desk.borrow_mut().release(x, y);
            area.queue_draw();
            set_cursor();
            let Some((source, strokes)) = card.and_then(|i| desk.borrow().export(i)) else {
                return;
            };
            // The application must live until the file is written.
            let hold = win.application().map(|a| a.hold());
            glib::spawn_future_local(async move {
                let _hold = hold;
                if let Err(reason) = export::choose(&win, strokes, source).await {
                    gtk::AlertDialog::builder()
                        .message("書き出せませんでした")
                        .detail(reason)
                        .build()
                        .show(Some(&win));
                }
            });
        }
    ));

    // A stylus always writes, with its pressure and every sample between two frames.
    let stylus = gtk::GestureStylus::new();
    stylus.set_stylus_only(true);
    stylus.connect_down(glib::clone!(
        #[strong]
        desk,
        #[strong]
        tool,
        #[weak]
        area,
        #[weak]
        pen,
        move |g, x, y| {
            let tool = match tool.get() {
                Tool::Hand => Tool::Note,
                t => t,
            };
            let mut d = desk.borrow_mut();
            d.press(x, y, tool, g.axis(gdk::AxisUse::Pressure));
            set_class(&pen, "stylus-live", d.writing() && tool == Tool::Note);
            area.queue_draw();
        }
    ));
    stylus.connect_motion(glib::clone!(
        #[strong]
        desk,
        #[weak]
        area,
        move |g, x, y| {
            let mut d = desk.borrow_mut();
            for e in g.backlog().unwrap_or_default() {
                let a = e.axes();
                let pressure = e.flags().contains(gdk::AxisFlags::PRESSURE);
                d.drag(a[1], a[2], pressure.then_some(a[5]));
            }
            let pressure = g.axis(gdk::AxisUse::Pressure);
            d.drag(x, y, pressure);
            if trace {
                eprintln!("stylus pressure={pressure:?}");
            }
            area.queue_draw();
        }
    ));
    stylus.connect_up(glib::clone!(
        #[strong]
        release,
        #[weak]
        pen,
        move |_, x, y| {
            pen.remove_css_class("stylus-live");
            release(x, y);
        }
    ));
    area.add_controller(stylus);

    let drag = gtk::GestureDrag::new();
    drag.set_button(0);
    let start = Rc::new(Cell::new((0., 0.)));
    drag.connect_drag_begin(glib::clone!(
        #[strong]
        desk,
        #[strong]
        tool,
        #[strong]
        space,
        #[strong]
        start,
        #[strong]
        set_cursor,
        #[weak]
        area,
        move |g, x, y| {
            let stylus = g.current_event().and_then(|e| e.device_tool()).is_some();
            let tool = match g.current_button() {
                _ if stylus => None,
                1 if !space.get() => Some(tool.get()),
                1 | 2 => Some(Tool::Pan),
                _ => None,
            };
            let Some(tool) = tool else {
                g.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            start.set((x, y));
            desk.borrow_mut().press(x, y, tool, None);
            set_cursor();
            area.queue_draw();
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[strong]
        desk,
        #[strong]
        start,
        #[weak]
        area,
        move |_, dx, dy| {
            let (x, y) = start.get();
            desk.borrow_mut().drag(x + dx, y + dy, None);
            area.queue_draw();
        }
    ));
    drag.connect_drag_end(move |_, dx, dy| {
        let (x, y) = start.get();
        release(x + dx, y + dy);
    });
    area.add_controller(drag);

    let double = gtk::GestureClick::new();
    double.set_button(1);
    double.connect_released(glib::clone!(
        #[strong]
        desk,
        #[strong]
        tool,
        #[strong]
        space,
        move |g, n, x, y| {
            let stylus = g.current_event().and_then(|e| e.device_tool()).is_some();
            if n == 2 && tool.get() == Tool::Hand && !space.get() && !stylus {
                desk.borrow_mut().focus(x, y);
            }
        }
    ));
    area.add_controller(double);

    // --- Right click ---
    let menu = gtk::Popover::new();
    menu.set_parent(&area);
    menu.connect_closed(glib::clone!(
        #[strong]
        desk,
        #[weak]
        area,
        move |_| {
            desk.borrow_mut().selected = None;
            area.queue_draw();
        }
    ));
    area.connect_unrealize(glib::clone!(
        #[weak]
        menu,
        move |_| menu.unparent()
    ));
    let context = gtk::GestureClick::new();
    context.set_button(3);
    context.connect_pressed(glib::clone!(
        #[strong]
        desk,
        #[weak]
        area,
        #[weak]
        menu,
        move |_, _, x, y| {
            let commands = desk.borrow_mut().commands(x, y);
            if commands.is_empty() {
                return;
            }
            let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for (label, command) in commands {
                let item = gtk::Button::with_label(&label);
                item.add_css_class("flat");
                let command = Cell::new(Some(command));
                item.connect_clicked(glib::clone!(
                    #[strong]
                    desk,
                    #[weak]
                    menu,
                    move |_| {
                        if let Some(command) = command.take() {
                            desk.borrow_mut().run(command);
                        }
                        menu.popdown();
                    }
                ));
                list.append(&item);
            }
            menu.set_child(Some(&list));
            menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            menu.popup();
            area.queue_draw();
        }
    ));
    area.add_controller(context);
    let dropped = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    dropped.connect_drop(glib::clone!(
        #[strong]
        desk,
        move |_, value, mut x, y| {
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let mut d = desk.borrow_mut();
            for path in list.files().iter().filter_map(|f| f.path()) {
                d.add(path, Some((x, y)));
                x += d.last_width();
            }
            true
        }
    ));
    area.add_controller(dropped);

    // --- Keyboard ---
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[strong]
        desk,
        #[strong]
        tool,
        #[strong]
        space,
        #[strong]
        set_cursor,
        #[weak]
        win,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, mods| {
            use gdk::Key;
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let mut d = desk.borrow_mut();
            match key {
                Key::z | Key::Z if ctrl && !shift => d.undo(),
                Key::z | Key::Z | Key::y | Key::Y if ctrl => d.redo(),
                Key::o if ctrl => {
                    drop(d);
                    add.emit_clicked()
                }
                Key::_0 => d.fit(),
                Key::_1 => d.actual_size(),
                Key::plus | Key::equal | Key::KP_Add => d.zoom_step(1. / 0.7),
                Key::minus | Key::KP_Subtract => d.zoom_step(0.7),
                Key::Page_Up => d.turn(-1),
                Key::Page_Down => d.turn(1),
                Key::Left | Key::Up if d.previewing() => d.turn(-1),
                Key::Right | Key::Down if d.previewing() => d.turn(1),
                Key::Left => d.pan(-96., 0.),
                Key::Right => d.pan(96., 0.),
                Key::Up => d.pan(0., -96.),
                Key::Down => d.pan(0., 96.),
                Key::F11 => {
                    drop(d);
                    full.emit_clicked()
                }
                Key::Escape if d.dismiss() => {}
                Key::Escape if win.is_fullscreen() => {
                    drop(d);
                    win.unfullscreen()
                }
                Key::Escape if tool.get() != Tool::Hand => {
                    drop(d);
                    set_tool(Tool::Hand)
                }
                Key::space => {
                    drop(d);
                    space.set(true);
                    set_cursor();
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    keys.connect_key_released(glib::clone!(
        #[strong]
        space,
        #[strong]
        set_cursor,
        move |_, key, _, _| {
            if key == gdk::Key::space {
                space.set(false);
                set_cursor();
            }
        }
    ));
    win.add_controller(keys);

    // --- Frames and saving ---
    let files = Cell::new(files);
    let frames = Cell::new((0_u32, Instant::now()));
    pic.add_tick_callback(glib::clone!(
        #[strong]
        desk,
        #[weak]
        area,
        #[upgrade_or]
        glib::ControlFlow::Break,
        move |pic, _| {
            let mut d = desk.borrow_mut();
            d.resize(pic.width() as f64, pic.height() as f64);
            if d.size().0 > 1. {
                for path in files.take() {
                    d.add(path, None);
                }
            }
            let writing = d.writing();
            set_class(&dock, "drawing-active", writing);
            dock.set_can_target(!writing);
            if d.tick() {
                let snap = gtk::Snapshot::new();
                d.draw(&snap, pic.scale_factor());
                let size = gtk::graphene::Size::new(d.size().0 as f32, d.size().1 as f32);
                pic.set_paintable(snap.to_paintable(Some(&size)).as_ref());
                area.queue_draw();
                undo.set_sensitive(d.can_undo());
                redo.set_sensitive(d.can_redo());
                zoom.set_label(&format!("{:.0}%", d.zoom() * 100.));
                let message = d.notice();
                notice.set_text(&message);
                notice.set_visible(!message.is_empty());
                minimap.sync(&d);
                let (n, since) = frames.get();
                frames.set((n + 1, since));
            }
            let (n, since) = frames.get();
            let elapsed = since.elapsed().as_secs_f64();
            if trace && elapsed >= 1. {
                frames.set((0, Instant::now()));
                if n > 0 {
                    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
                    let rss = status.lines().find(|s| s.starts_with("VmRSS:"));
                    eprintln!("canvas_fps={:.1} {}", n as f64 / elapsed, rss.unwrap_or(""));
                }
            }
            glib::ControlFlow::Continue
        }
    ));
    let weak = Rc::downgrade(&desk);
    let ticks = Cell::new(0);
    glib::timeout_add_local(Duration::from_millis(900), move || {
        let Some(desk) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let mut d = desk.borrow_mut();
        d.autosave();
        ticks.set(ticks.get() + 1);
        if ticks.get() % 3 == 0 {
            d.refresh();
        }
        glib::ControlFlow::Continue
    });
    win.connect_close_request(move |_| {
        let mut d = desk.borrow_mut();
        // Ink that the pen is still writing is kept, too.
        d.release(-1., -1.);
        if let Err(e) = d.save() {
            d.say(&e);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.present();
}
