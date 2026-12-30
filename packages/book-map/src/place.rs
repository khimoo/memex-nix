//! Which files a desk may hold, and how its layout file names them.

use gtk::glib;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A desk file with this ending belongs to the folder it is in. Every other desk file
/// holds Library files only, in the format that older versions read.
pub const FOLDER_DESK: &str = ".bookmap.json";

/// Where a desk looks for its files. All paths are canonical.
#[derive(Clone)]
pub struct Place {
    pub root: PathBuf,
    pub library: PathBuf,
    pub folder: Option<PathBuf>,
}
impl Place {
    /// Returns the desk at `path` with the path of its file.
    pub fn open(root: &Path, path: &Path) -> Result<(Self, PathBuf), String> {
        let library = library(root);
        if let Some(file) = folder_desk(path) {
            let root = root.canonicalize().map_err(|e| e.to_string())?;
            let file = std::path::absolute(file).map_err(|e| e.to_string())?;
            let folder = file.parent().unwrap().canonicalize();
            let folder = folder.map_err(|e| e.to_string())?;
            if folder == root || !folder.strip_prefix(&root).is_ok_and(visible) {
                return Err(format!(
                    "{} の中のフォルダを指定してください。隠しフォルダは使えません",
                    root.display()
                ));
            }
            let file = folder.join(file.file_name().unwrap());
            if file.is_symlink() {
                return Err("机の配置ファイルがシンボリックリンクです".into());
            }
            let place = Self {
                root,
                library,
                folder: Some(folder),
            };
            return Ok((place, file));
        }
        fs::create_dir_all(root.join("Desks")).map_err(|e| e.to_string())?;
        let library = library.canonicalize().map_err(|e| e.to_string())?;
        let place = Self {
            root: root.canonicalize().map_err(|e| e.to_string())?,
            library,
            folder: None,
        };
        Ok((place, path.into()))
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    Desk,
    Root,
}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    /// What `relative` starts from. None is the Library, and only then `id` has a meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base: Option<Base>,
    id: Option<String>,
    pub relative: PathBuf,
}
#[derive(Deserialize)]
struct Book {
    id: String,
    pdf: String,
}

fn marker(dir: &Path) -> Option<Book> {
    serde_json::from_slice(&fs::read(dir.join(".reading.json")).ok()?).ok()
}
fn within(path: &Path) -> bool {
    path.components()
        .all(|p| matches!(p, std::path::Component::Normal(_)))
}
/// Hidden names in the Vault are the data of Git, Obsidian and the sync tools.
fn visible(path: &Path) -> bool {
    within(path)
        && path
            .iter()
            .all(|name| !name.as_encoded_bytes().starts_with(b"."))
}
impl Source {
    pub fn new(place: &Place, path: &Path) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        let Some(folder) = &place.folder else {
            return Self::in_library(&place.library, &path);
        };
        let shared = path
            .strip_prefix(&place.root)
            .map_err(|_| "Vault 内の資料を選んでください")?;
        if !visible(shared) {
            return Err("隠しファイルと隠しフォルダの中の資料は置けません".into());
        }
        if !path.is_file() {
            return Err("ファイルを選んでください".into());
        }
        let (base, relative) = match path.strip_prefix(folder) {
            Ok(local) => (Base::Desk, local),
            Err(_) => (Base::Root, shared),
        };
        Ok(Self {
            base: Some(base),
            id: None,
            relative: relative.into(),
        })
    }
    fn in_library(lib: &Path, path: &Path) -> Result<Self, String> {
        let rel = path
            .strip_prefix(lib)
            .map_err(|_| "Library 内の資料を選んでください")?;
        if !path.is_file() {
            return Err("ファイルを選んでください".into());
        }
        let first = rel.iter().next().unwrap();
        let folder = lib.join(first);
        if let Some(book) = marker(&folder) {
            let mut relative = rel.strip_prefix(first).unwrap().to_owned();
            if relative == Path::new(&book.pdf) {
                relative.clear()
            }
            return Ok(Self {
                base: None,
                id: Some(book.id),
                relative,
            });
        }
        Ok(Self {
            base: None,
            id: None,
            relative: rel.into(),
        })
    }
    pub fn resolve(&self, place: &Place) -> Option<PathBuf> {
        let dir = match self.base {
            None => {
                let path = self.resolve_in_library(&place.library)?;
                if place.folder.is_some() && !path.strip_prefix(&place.root).is_ok_and(visible) {
                    return None;
                }
                return Some(path);
            }
            Some(Base::Desk) => place.folder.as_ref()?,
            Some(Base::Root) => &place.root,
        };
        if !visible(&self.relative) {
            return None;
        }
        // Symbolic links may lead to another place in the Vault, but not out of it.
        let path = dir.join(&self.relative).canonicalize().ok()?;
        (path.strip_prefix(&place.root).is_ok_and(visible) && path.is_file()).then_some(path)
    }
    fn resolve_in_library(&self, lib: &Path) -> Option<PathBuf> {
        let path = if let Some(id) = &self.id {
            fs::read_dir(lib).ok()?.flatten().find_map(|f| {
                let b = marker(&f.path())?;
                if &b.id != id {
                    return None;
                }
                let rel = if self.relative.as_os_str().is_empty() {
                    Path::new(&b.pdf)
                } else {
                    &self.relative
                };
                within(rel).then(|| f.path().join(rel))
            })?
        } else {
            if !within(&self.relative) {
                return None;
            }
            lib.join(&self.relative)
        };
        path.canonicalize()
            .ok()
            .filter(|p| p.starts_with(lib) && p.is_file())
    }
}
pub fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

pub fn library(root: &Path) -> PathBuf {
    let library = root.join("Library");
    library.canonicalize().unwrap_or(library)
}
/// Takes the desk out of `args`, if they start with one. The rest are files to add.
pub fn take_desk(root: &Path, args: &mut Vec<PathBuf>) -> Option<PathBuf> {
    let first = args.first()?;
    (folder_desk(first).is_some() || is_desk(&library(root), first)).then(|| args.remove(0))
}
/// The desk file, if `path` is a folder or the desk file of one.
fn folder_desk(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Some(path.join(FOLDER_DESK));
    }
    let name = path.file_name()?.to_str()?;
    name.ends_with(FOLDER_DESK).then(|| path.into())
}
/// A new name beside `file` that opens as the same kind of desk.
pub fn copy_of(file: &Path) -> PathBuf {
    let ending = folder_desk(file).map_or(".json", |_| FOLDER_DESK);
    file.with_file_name(format!("別の配置-{}{ending}", glib::uuid_string_random()))
}
fn is_desk(lib: &Path, path: &Path) -> bool {
    // A new desk does not exist yet, so only its folder can be resolved.
    let folder = std::path::absolute(path)
        .ok()
        .and_then(|p| p.parent()?.canonicalize().ok());
    ext(path) == "json" && !folder.is_some_and(|f| f.starts_with(lib))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn library_desk(lib: &Path) -> Place {
        Place {
            root: lib.into(),
            library: lib.into(),
            folder: None,
        }
    }
    /// A Vault with one file of each kind that a desk can show.
    fn vault() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("Vault");
        for path in [
            "Library/本/本.pdf",
            "attachments/図.png",
            "Desks/卒論/訳.md",
            "Desks/卒論/図/a.png",
            "Desks/卒論/.envrc",
            ".obsidian/app.json",
            "../外/秘密.md",
        ] {
            let path = root.join(path);
            fs::create_dir_all(&root).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "test").unwrap();
        }
        (tmp, root)
    }
    fn open(root: &Path, desk: &str) -> Result<(Place, PathBuf), String> {
        Place::open(root, &root.join(desk))
    }
    fn json(source: &Source) -> serde_json::Value {
        serde_json::to_value(source).unwrap()
    }
    #[test]
    fn folder_desk_keeps_its_files_when_it_moves() {
        let (_tmp, root) = vault();
        let (place, file) = open(&root, "Desks/卒論").unwrap();
        assert_eq!(file, root.join("Desks/卒論/.bookmap.json"));
        let saved = [
            ("Desks/卒論/訳.md", "desk", "訳.md"),
            ("Desks/卒論/図/a.png", "desk", "図/a.png"),
            ("Library/本/本.pdf", "root", "Library/本/本.pdf"),
            ("attachments/図.png", "root", "attachments/図.png"),
        ]
        .map(|(path, base, relative)| {
            let saved = json(&Source::new(&place, &root.join(path)).unwrap());
            assert_eq!(saved["base"], base);
            assert_eq!(saved["relative"], relative);
            saved
        });
        fs::rename(root.join("Desks/卒論"), root.join("完成")).unwrap();
        let (place, _) = open(&root, "完成/.bookmap.json").unwrap();
        for (saved, path) in saved.into_iter().zip([
            "完成/訳.md",
            "完成/図/a.png",
            "Library/本/本.pdf",
            "attachments/図.png",
        ]) {
            let source: Source = serde_json::from_value(saved).unwrap();
            assert_eq!(source.resolve(&place), Some(root.join(path)));
        }
    }
    #[test]
    fn folder_desk_stays_in_the_visible_vault() {
        use std::os::unix::fs::symlink;
        let (_tmp, root) = vault();
        let (place, _) = open(&root, "Desks/卒論").unwrap();
        let desk = root.join("Desks/卒論");
        for (link, to) in [
            ("外.md", "../外/秘密.md"),
            ("隠し.json", ".obsidian/app.json"),
            ("本.pdf", "Library/本/本.pdf"),
        ] {
            symlink(root.join(to), desk.join(link)).unwrap();
        }
        symlink(root.join("../外"), root.join("外")).unwrap();
        for path in [
            "../外/秘密.md",
            "外/秘密.md",
            "Desks/卒論/外.md",
            "Desks/卒論/隠し.json",
            "Desks/卒論/.envrc",
            ".obsidian/app.json",
            "attachments",
        ] {
            assert!(Source::new(&place, &root.join(path)).is_err(), "{path}");
        }
        let resolve = |base: &str, relative: &str| {
            let source = serde_json::json!({ "base": base, "relative": relative });
            let source: Source = serde_json::from_value(source).unwrap();
            source.resolve(&place)
        };
        let hidden = root.join("Library/.hidden");
        fs::write(&hidden, "hidden").unwrap();
        let legacy: Source = serde_json::from_str(r#"{"relative":".hidden"}"#).unwrap();
        assert_eq!(legacy.resolve(&place), None);
        let outside = root.join("../外/秘密.md").canonicalize().unwrap();
        for (base, relative) in [
            ("desk", "../../attachments/図.png"),
            ("desk", "外.md"),
            ("desk", "隠し.json"),
            ("desk", ".envrc"),
            ("desk", ""),
            ("root", "../外/秘密.md"),
            ("root", "外/秘密.md"),
            ("root", "Desks/../.obsidian/app.json"),
            ("root", ".obsidian/app.json"),
            ("root", outside.to_str().unwrap()),
        ] {
            assert_eq!(resolve(base, relative), None, "{base} {relative}");
        }
        let book = root.join("Library/本/本.pdf");
        assert_eq!(resolve("desk", "本.pdf"), Some(book.clone()));
        let linked = Source::new(&place, &desk.join("本.pdf")).unwrap();
        assert_eq!(linked.resolve(&place), Some(book));

        for path in ["", "../外", "外", ".obsidian", "Desks/../../外"] {
            assert!(open(&root, path).is_err(), "{path}");
        }
        assert!(open(&root, "Library/本").is_ok());
        symlink(root.join("../外/秘密.md"), desk.join(".bookmap.json")).unwrap();
        assert!(open(&root, "Desks/卒論").is_err());
    }
    #[test]
    fn only_a_named_desk_opens_without_a_choice() {
        let (_tmp, root) = vault();
        fs::create_dir(root.join("Desks/机")).unwrap();
        for desk in ["Desks/机.json", "Desks/机/.bookmap.json"] {
            fs::write(root.join(desk), "{}").unwrap();
        }
        let book = "Library/本/本.pdf";
        for (args, desk, files) in [
            (vec![], None, vec![]),
            (vec![book], None, vec![book]),
            (
                vec!["Library/a.json", book],
                None,
                vec!["Library/a.json", book],
            ),
            (vec!["Desks/卒論", book], Some("Desks/卒論"), vec![book]),
            (
                vec!["Desks/机.json", book],
                Some("Desks/机.json"),
                vec![book],
            ),
            (vec!["Desks/新.json"], Some("Desks/新.json"), vec![]),
        ] {
            let paths = |v: &[&str]| v.iter().map(|p| root.join(p)).collect::<Vec<_>>();
            let mut rest = paths(&args);
            let taken = take_desk(&root, &mut rest);
            assert_eq!(taken, desk.map(|d| root.join(d)), "{args:?}");
            assert_eq!(rest, paths(&files), "{args:?}");
        }
    }
    #[test]
    fn conflict_copy_opens_as_the_same_kind_of_desk() {
        let (_tmp, root) = vault();
        for (desk, folder) in [
            ("Desks/卒論", Some(root.join("Desks/卒論"))),
            ("Desks/机.json", None),
        ] {
            let (_, file) = open(&root, desk).unwrap();
            let copy = copy_of(&file);
            assert_ne!(copy, file);
            let (place, reopened) = open(&root, copy.to_str().unwrap()).unwrap();
            assert_eq!((place.folder, reopened), (folder, copy));
        }
    }
    #[test]
    fn reading_rename_and_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().canonicalize().unwrap();
        let place = library_desk(&lib);
        let folder = lib.join("A");
        fs::create_dir(&folder).unwrap();
        fs::write(
            folder.join(".reading.json"),
            r#"{"pdf":"A.pdf","id":"test"}"#,
        )
        .unwrap();
        for name in ["A.pdf", "日本語訳.md"] {
            fs::write(folder.join(name), "test").unwrap()
        }
        let sources =
            ["A.pdf", "日本語訳.md"].map(|name| Source::new(&place, &folder.join(name)).unwrap());
        let renamed = lib.join("B");
        fs::rename(folder, &renamed).unwrap();
        fs::rename(renamed.join("A.pdf"), renamed.join("B.pdf")).unwrap();
        fs::write(
            renamed.join(".reading.json"),
            r#"{"pdf":"B.pdf","id":"test"}"#,
        )
        .unwrap();
        assert_eq!(sources[0].resolve(&place), Some(renamed.join("B.pdf")));
        assert_eq!(
            sources[1].resolve(&place),
            Some(renamed.join("日本語訳.md"))
        );
        let outside = Source {
            base: None,
            id: None,
            relative: "../outside.md".into(),
        };
        assert_eq!(outside.resolve(&place), None);
    }
    #[test]
    fn json_is_a_desk_only_outside_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let lib = root.join("Library");
        for dir in ["Library/本", "Desks"] {
            fs::create_dir_all(root.join(dir)).unwrap()
        }
        for (path, desk) in [
            ("Desks/机.json", true),
            ("Library/../Desks/机.json", true),
            ("Library/a.json", false),
            ("Library/本/a.JSON", false),
            ("Desks/../Library/a.json", false),
            ("Desks/a.md", false),
        ] {
            assert_eq!(is_desk(&lib, &root.join(path)), desk, "{path}");
        }
    }
    #[test]
    fn library_desks_keep_their_format() {
        let (_tmp, root) = vault();
        let saved: Source = serde_json::from_str(r#"{"id":null,"relative":"本/本.pdf"}"#).unwrap();
        let book = root.join("Library/本/本.pdf");
        for desk in ["Desks/机.json", "Desks/別の机.json"] {
            let (place, path) = open(&root, desk).unwrap();
            assert_eq!(path, root.join(desk));
            assert_eq!(saved.resolve(&place), Some(book.clone()));
            assert_eq!(Source::new(&place, &book).unwrap(), saved);
            assert!(Source::new(&place, &root.join("attachments/図.png")).is_err());
        }
        // The same cards still open after the file is moved into a folder.
        let (place, _) = open(&root, "Desks/卒論").unwrap();
        assert_eq!(saved.resolve(&place), Some(book));

        let unknown = r#"{"base":"cloud","relative":"本/本.pdf"}"#;
        assert!(serde_json::from_str::<Source>(unknown).is_err());
    }
}
