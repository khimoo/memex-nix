use crate::{ink::Ink, pdf};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    ffi::CString,
    path::{Path, PathBuf},
    rc::Rc,
};

fn profile() -> Result<CString, String> {
    let file = glib::user_data_dir().join("book-map/quaderno.json");
    let raw = std::fs::read(file).map_err(|_| "QUADERNOの端末情報が見つかりません。")?;
    let data: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| "端末情報を読み取れませんでした。")?;
    let id = data["device_id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("端末IDがありません。")?;
    let custom =
        serde_json::json!({"version":"DPT:V2.00","device_id":id,"pen_type":"BallpointPen"});
    CString::new(custom.to_string()).map_err(|e| e.to_string())
}

#[derive(Clone)]
pub struct Source {
    path: PathBuf,
    modified: std::time::SystemTime,
}
impl Source {
    pub fn new(path: &Path) -> std::io::Result<Self> {
        let path = path.canonicalize()?;
        Ok(Self {
            modified: path.metadata()?.modified()?,
            path,
        })
    }
    fn save(
        &self,
        dest: &Path,
        ink: &[crate::ink::Stroke],
        device: bool,
    ) -> Result<(), String> {
        if self.path.metadata().and_then(|m| m.modified()).ok() != Some(self.modified) {
            return Err("元のPDFが更新されました。開き直してください。".into());
        }
        pdf::export(
            &self.path,
            dest,
            ink,
            if device { Some(profile()?) } else { None },
        )
    }
}

pub fn attach(
    button: &gtk::Button,
    window: &gtk::ApplicationWindow,
    ink: Rc<RefCell<Ink>>,
    source: Source,
) {
    button.connect_clicked(glib::clone!(
        #[weak]
        window,
        move |button| {
            let ink = ink.clone();
            let source = source.clone();
            let hold = window.application().unwrap().hold();
            button.set_sensitive(false);
            let button = button.clone();
            glib::spawn_future_local(async move {
                let _hold = hold;
                let result = choose(&window, ink, source).await;
                button.set_sensitive(true);
                if let Err(reason) = result {
                    gtk::AlertDialog::builder()
                        .message("書き出せませんでした")
                        .detail(reason)
                        .build()
                        .show(Some(&window));
                }
            });
        }
    ));
}

async fn choose(
    window: &gtk::ApplicationWindow,
    ink: Rc<RefCell<Ink>>,
    source: Source,
) -> Result<(), String> {
    let strokes: Vec<_> = ink
        .borrow()
        .strokes
        .iter()
        .filter(|s| s.pdf.is_some())
        .cloned()
        .collect();
    if strokes.is_empty() {
        return Err("下の「PDF」を選んでページに書き込んでください。".into());
    }
    let choice = gtk::AlertDialog::builder()
        .message("注釈を含めて別のPDFに書き出します")
        .detail("QUADERNO用には端末IDが入ります。ノートの線は含めず、非表示の注釈も含めます。")
        .buttons(["キャンセル", "通常のPDF", "QUADERNO用"])
        .cancel_button(0)
        .build()
        .choose_future(Some(window))
        .await
        .unwrap_or(0);
    if choice == 0 {
        return Ok(());
    }
    let name = source
        .path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    // GTK aborts the process if its native file chooser cannot load this schema.
    if gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.gtk.gtk4.Settings.FileChooser", true))
        .is_none()
    {
        return Err("保存画面を開けません。nix develop から起動してください。".into());
    }
    let dialog = gtk::FileDialog::builder()
        .title("PDFを書き出す")
        .initial_name(format!(
            "{name}-{}.pdf",
            if choice == 2 { "quaderno" } else { "ink" }
        ))
        .build();
    let dest = match dialog.save_future(Some(window)).await {
        Ok(f) => f.path().ok_or("このPCの保存先を選んでください。")?,
        Err(e)
            if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) =>
        {
            return Ok(());
        }
        Err(e) => return Err(e.to_string()),
    };
    let dest = if dest.extension().is_none() {
        dest.with_extension("pdf")
    } else {
        dest
    };
    gio::spawn_blocking(move || source.save(&dest, &strokes, choice == 2))
        .await
        .map_err(|_| "書き出しに失敗しました。")?
}
