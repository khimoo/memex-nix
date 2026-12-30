//! Handwriting on PDFs that move, change and are shared between PCs.

use super::{
    tests::{Vault, book},
    *,
};
use std::collections::{BTreeMap, BTreeSet};

type Files = BTreeMap<PathBuf, Vec<u8>>;

const BOOK: &str = "Library/本.pdf";

impl Vault {
    fn put(&self, file: &str, names: &str) {
        // One letter for each page. `-` is a blank page.
        let names = names.chars().map(|c| c.to_string().replace('-', ""));
        fs::write(self.root.join(file), book(&names.collect::<Vec<_>>())).unwrap();
    }
    fn mv(&self, from: &str, to: &str) {
        fs::rename(self.root.join(from), self.root.join(to)).unwrap();
    }
    /// Another PC with the same files. Its handwriting and its Library arrive one by one.
    fn copy(&self) -> Self {
        let other = Vault::new();
        fs::remove_file(other.root.join(BOOK)).unwrap();
        other.pull(self, "Library");
        other.pull(self, "Desks");
        other
    }
    /// Takes the files of another PC, as Git does when no file changed on both sides.
    fn pull(&self, from: &Self, folder: &str) {
        for file in fs::read_dir(from.root.join(folder)).unwrap().flatten() {
            let path = format!("{folder}/{}", file.file_name().to_str().unwrap());
            if file.path().is_dir() {
                fs::create_dir_all(self.root.join(&path)).unwrap();
                self.pull(from, &path);
            } else if !path.ends_with(".bookmap.json") {
                fs::copy(file.path(), self.root.join(&path)).unwrap();
            }
        }
    }
    /// The shared handwriting.
    fn shared(&self) -> Files {
        let mut files = Files::new();
        for folder in fs::read_dir(self.root.join("Desks/.bookmap"))
            .unwrap()
            .flatten()
        {
            for file in fs::read_dir(folder.path()).unwrap().flatten() {
                let path = file.path().strip_prefix(&self.root).unwrap().to_owned();
                files.insert(path, fs::read(file.path()).unwrap());
            }
        }
        files
    }
    /// Merges the shared handwriting of two PCs as Git does. `base` is what both had before.
    fn sync(&self, other: &Self, base: &mut Files) {
        let (a, b) = (self.shared(), other.shared());
        let paths: BTreeSet<_> = a.keys().chain(b.keys()).cloned().collect();
        for path in paths {
            let (ours, theirs, old) = (a.get(&path), b.get(&path), base.get(&path));
            let merged = match (ours == old, theirs == old) {
                (true, _) => theirs,
                (_, true) => ours,
                _ if ours == theirs => ours,
                _ => panic!("both PCs wrote {}", path.display()),
            };
            for v in [self, other] {
                let file = v.root.join(&path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                if fs::read(&file).ok().as_ref() != merged {
                    fs::write(file, merged.unwrap()).unwrap();
                }
            }
            base.insert(path, merged.unwrap().clone());
        }
    }
    /// Writes a notebook as the version before did, and returns its file.
    fn old_notebook(&self, file: &str, pages: usize, steps: &[&str], cursor: usize) -> PathBuf {
        let data = self.root.join("data");
        fs::create_dir_all(&data).unwrap();
        let path = self.root.join(file);
        let key = glib::compute_checksum_for_data(
            glib::ChecksumType::Sha256,
            path.as_os_str().as_encoded_bytes(),
        );
        let file = data.join(format!("{}-{pages}.sqlite3", key.unwrap()));
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch(
            "CREATE TABLE history(id INTEGER PRIMARY KEY, edit TEXT NOT NULL);
             CREATE TABLE state(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL);",
        )
        .unwrap();
        for (i, step) in steps.iter().enumerate() {
            db.execute("INSERT INTO history VALUES(?1,?2)", (i + 1, step))
                .unwrap();
        }
        db.execute("INSERT INTO state VALUES(1,?1)", [cursor])
            .unwrap();
        file
    }
}
impl Desk {
    /// Writes a line on the page that a card shows.
    fn note(&mut self, card: usize, page: i32) {
        self.turn_to(card, page);
        let line = [self.at(card, 0.2, 0.2), self.at(card, 0.4, 0.3)];
        self.stroke(Tool::Note, &line);
    }
    /// The number of lines on each page of a card.
    fn ink_by_page(&self, card: usize) -> Vec<usize> {
        let (_, doc) = self.doc(card).unwrap();
        let mut count = vec![0; doc.contents.pages.len()];
        for (page, _) in doc.notes.as_ref().unwrap().strokes() {
            count[page as usize] += 1;
        }
        count
    }
    fn lost(&self, card: usize) -> usize {
        let notes = self.doc(card).unwrap().1.notes.as_ref().unwrap();
        notes.lost().values().sum()
    }
    fn choose(&mut self, card: usize, label: &str) {
        self.read_page(card);
        let (x, y) = self.at(card, 0.7, 0.7);
        let commands = self.commands(x, y);
        let labels: Vec<_> = commands.iter().map(|(l, _)| l.clone()).collect();
        let command = commands.into_iter().find(|(l, _)| l.contains(label));
        self.run(command.unwrap_or_else(|| panic!("{labels:?}")).1);
    }
}
const PLAIN: &str = r#"{"AddStroke":{"pdf":null,"points":[[1400.0,900.0,0.5],[1420.0,910.0,0.7]],"min_x":1400.0,"min_y":900.0,"max_x":1420.0,"max_y":910.0}}"#;

#[test]
fn ink_and_cards_follow_their_pages() {
    for (after, ink, lost) in [
        ("xabc-de", vec![0, 0, 1, 0, 1, 0, 0], 0),
        ("ac-de", vec![0, 0, 1, 0, 0], 1),
        // The number of pages stays the same.
        ("b-aced", vec![1, 1, 0, 0, 0, 0], 0),
        ("axc-de", vec![0, 0, 0, 1, 0, 0], 1),
        ("abc--de", vec![0, 1, 0, 0, 0, 0, 0], 1),
    ] {
        let v = Vault::new();
        v.put(BOOK, "abc-de");
        let mut d = v.with(&[BOOK]);
        d.note(0, 3);
        d.note(0, 1);
        v.put(BOOK, after);
        let check = |d: &Desk| {
            assert_eq!(
                (d.ink_by_page(0), d.lost(0)),
                (ink.clone(), lost),
                "{after}"
            );
            let page = after.find('b').map(|p| p as i32);
            assert_eq!(d.contents[0].page, page, "{after}");
            assert_eq!(d.notice().is_empty(), lost == 0, "{after}");
        };
        d.refresh();
        check(&d);
        d.save().unwrap();
        drop(d);
        check(&v.open("Desks/机"));
        // Nothing was thrown away.
        v.put(BOOK, "abc-de");
        assert_eq!(v.open("Desks/机").ink_by_page(0), [0, 1, 0, 1, 0, 0]);
    }
}
#[test]
fn a_page_that_is_gone_takes_no_ink_and_can_be_given_a_new_place() {
    let v = Vault::new();
    v.put(BOOK, "abc");
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    d.note(0, 1);
    v.put(BOOK, "axc");
    d.refresh();
    assert!(d.is_lost(0));
    let before = d.undo.len();
    let line = [d.at(0, 0.2, 0.2), d.at(0, 0.4, 0.3)];
    d.stroke(Tool::Note, &line);
    assert_eq!(d.undo.len(), before);

    d.turn_to(0, 1);
    d.choose(0, "2ページにあった手書き（2 本）");
    assert_eq!((d.ink_by_page(0), d.lost(0)), (vec![0, 2, 0], 0));
    assert_eq!(d.notice(), "");
    d.undo();
    assert_eq!((d.ink_by_page(0), d.lost(0)), (vec![0, 0, 0], 2));
    d.choose(0, "すべて消す");
    assert_eq!((d.lost(0), d.notice().as_str()), (0, ""));
    d.undo();
    d.redo();
    d.undo();
    assert_eq!(d.lost(0), 2);
}
#[test]
fn ink_moves_with_its_pdf_and_not_to_a_copy() {
    let v = Vault::new();
    let mut d = v.with(&[BOOK]);
    d.note(0, 4);
    drop(d);
    fs::copy(v.root.join(BOOK), v.root.join("Library/写し.pdf")).unwrap();
    let mut d = v.with(&["Library/写し.pdf"]);
    assert_eq!((d.ink_by_page(1)[4], d.notice().as_str()), (0, ""));
    d.note(1, 7);
    drop(d);
    v.mv(BOOK, "Library/新しい名前.pdf");
    let mut d = v.with(&["Library/新しい名前.pdf"]);
    d.refresh();
    let ink = d.ink_by_page(2);
    assert_eq!((ink[4], ink[7], d.notice().as_str()), (1, 0, ""));
    drop(d);
    // Two PDFs change their names.
    fs::write(v.root.join("Library/a.pdf"), book(&["x", "y"])).unwrap();
    let mut d = v.with(&["Library/a.pdf"]);
    let card = d.contents.len() - 1;
    d.note(card, 1);
    drop(d);
    v.mv("Library/a.pdf", "Library/s.pdf");
    v.mv("Library/新しい名前.pdf", "Library/a.pdf");
    v.mv("Library/s.pdf", "Library/新しい名前.pdf");
    fs::remove_file(v.root.join("Desks/机/.bookmap.json")).unwrap();
    let d = v.with(&["Library/a.pdf", "Library/新しい名前.pdf"]);
    assert_eq!(d.ink_by_page(0)[4], 1);
    assert_eq!(d.ink_by_page(1), [0, 1]);
}
#[test]
fn a_pdf_that_changed_after_its_move_is_offered_its_ink() {
    let v = Vault::new();
    v.put(BOOK, "abc");
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    drop(d);
    v.mv(BOOK, "Library/改訂.pdf");
    v.put("Library/改訂.pdf", "xabc");
    let mut d = v.with(&["Library/改訂.pdf"]);
    assert_eq!(d.ink_by_page(1), [0; 4]);
    assert!(d.notice().contains(BOOK));
    d.choose(1, "取り込む");
    assert_eq!(d.ink_by_page(1), [0, 0, 1, 0]);
    drop(d);
    let d = v.open("Desks/机");
    assert_eq!(
        (d.ink_by_page(1), d.notice().as_str()),
        (vec![0, 0, 1, 0], "")
    );
}
#[test]
fn the_ink_of_another_pdf_is_refused_for_good() {
    let v = Vault::new();
    v.put(BOOK, "abc");
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    drop(d);
    fs::remove_file(v.root.join(BOOK)).unwrap();
    v.put("Library/抜粋.pdf", "bx");
    let mut d = v.with(&["Library/抜粋.pdf"]);
    d.choose(1, "別の PDF のもの");
    assert_eq!((d.ink_by_page(1), d.notice().as_str()), (vec![0, 0], ""));
    drop(d);
    v.put(BOOK, "abc");
    let d = v.open("Desks/机");
    assert_eq!(d.notice(), "");
    assert_eq!(
        (d.ink_by_page(0), d.ink_by_page(1)),
        (vec![0, 1, 0], vec![0, 0])
    );
}
#[test]
fn another_pdf_at_the_same_path_does_not_show_the_ink() {
    let v = Vault::new();
    v.put(BOOK, "abc");
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    drop(d);
    v.mv(BOOK, "Library/元.pdf");
    v.put(BOOK, "xyz");
    let d = v.open("Desks/机");
    assert_eq!((d.ink_by_page(0), d.lost(0)), (vec![0; 3], 1));
    assert!(d.is_lost(0));
    drop(d);
    let d = v.with(&["Library/元.pdf"]);
    assert_eq!(d.ink_by_page(1), [0, 1, 0]);
    drop(d);
    let d = v.open("Desks/机");
    assert_eq!((d.ink_by_page(0), d.lost(0)), (vec![0; 3], 0));
}
#[test]
fn two_pcs_write_at_the_same_time() {
    let a = Vault::new();
    let b = a.copy();
    let (mut on_a, mut on_b) = (a.with(&[BOOK]), b.with(&[BOOK]));
    on_a.note(0, 1);
    on_a.note(0, 2);
    on_b.note(0, 2);
    on_b.note(0, 3);
    let mut base = Files::new();
    let mut exchange = |on_a: &mut Desk, on_b: &mut Desk| {
        a.sync(&b, &mut base);
        on_a.refresh();
        on_b.refresh();
        assert_eq!(on_a.ink_by_page(0), on_b.ink_by_page(0));
        on_a.ink_by_page(0)[..5].to_vec()
    };
    assert_eq!(exchange(&mut on_a, &mut on_b), [0, 1, 2, 1, 0]);
    // One PC erases every line while the other one goes on writing.
    on_a.run(Command::ClearNotes(a.root.join(BOOK)));
    on_b.note(0, 4);
    assert_eq!(exchange(&mut on_a, &mut on_b), [0, 0, 0, 0, 1]);
    on_a.undo();
    assert_eq!(exchange(&mut on_a, &mut on_b), [0, 1, 2, 1, 1]);
    // An undo on both PCs takes only the own last line away.
    on_a.undo();
    on_b.undo();
    assert_eq!(exchange(&mut on_a, &mut on_b), [0, 1, 1, 1, 0]);
    drop((on_a, on_b));
    assert_eq!(a.open("Desks/机").ink_by_page(0)[..5], [0, 1, 1, 1, 0]);
}
#[test]
fn pages_and_ink_can_arrive_in_any_order() {
    let a = Vault::new();
    a.put(BOOK, "abc");
    let b = a.copy();
    let mut on_b = b.with(&[BOOK]);
    on_b.note(0, 1);
    let mut on_a = a.with(&[BOOK]);
    on_a.note(0, 2);
    a.put(BOOK, "xabc");
    on_a.refresh();
    on_a.note(0, 0);
    a.pull(&b, "Desks");
    b.pull(&a, "Desks");
    on_a.refresh();
    on_b.refresh();
    assert_eq!(on_a.ink_by_page(0), [1, 0, 1, 1]);
    // The new page did not arrive yet.
    assert_eq!((on_b.ink_by_page(0), on_b.lost(0)), (vec![0, 1, 1], 1));
    b.pull(&a, "Library");
    on_b.refresh();
    assert_eq!((on_b.ink_by_page(0), on_b.lost(0)), (vec![1, 0, 1, 1], 0));
}
#[test]
fn a_moved_pdf_keeps_its_ink_on_the_other_pc() {
    let a = Vault::new();
    let b = a.copy();
    let mut on_b = b.with(&[BOOK]);
    let mut on_a = a.with(&[BOOK]);
    on_a.note(0, 1);
    drop(on_a);
    b.pull(&a, "Desks");
    on_b.refresh();
    assert_eq!(on_b.ink_by_page(0)[1], 1);
    // The note about the new path arrives before the PDF does.
    a.mv(BOOK, "Library/新.pdf");
    let mut on_a = a.with(&["Library/新.pdf"]);
    on_a.note(1, 2);
    b.pull(&a, "Desks");
    on_b.refresh();
    assert_eq!(on_b.ink_by_page(0)[1..3], [1, 1]);
    drop(on_b);
    let mut on_b = b.open("Desks/机");
    assert_eq!(on_b.ink_by_page(0)[1..3], [1, 1]);
    on_b.note(0, 3);
    drop(on_b);
    b.mv(BOOK, "Library/新.pdf");
    let on_b = b.with(&["Library/新.pdf"]);
    assert_eq!(
        (on_b.ink_by_page(1)[1..4].to_vec(), on_b.notice().as_str()),
        (vec![1, 1, 1], "")
    );
}
#[test]
fn ink_for_a_pdf_that_did_not_arrive_is_not_shown_on_an_equal_one() {
    let a = Vault::new();
    a.put("Library/用紙.pdf", "---");
    let b = a.copy();
    fs::copy(
        a.root.join("Library/用紙.pdf"),
        a.root.join("Library/日記.pdf"),
    )
    .unwrap();
    let mut on_a = a.with(&["Library/日記.pdf"]);
    on_a.note(0, 1);
    b.pull(&a, "Desks");
    let on_b = b.with(&["Library/用紙.pdf"]);
    assert_eq!(on_b.ink_by_page(0), [0; 3]);
    assert!(on_b.notice().contains("Library/日記.pdf"));
    drop(on_b);
    b.pull(&a, "Library");
    let on_b = b.with(&["Library/日記.pdf"]);
    assert_eq!(
        (on_b.ink_by_page(0), on_b.ink_by_page(1)),
        (vec![0; 3], vec![0, 1, 0])
    );
    assert_eq!(on_b.notice(), "");
}
#[test]
fn an_old_notebook_is_taken_over_once_and_stays_as_it_was() {
    let v = Vault::new();
    // 100 pages were in 15 columns, so page 18 was the third one of the second row.
    let old = v.old_notebook(BOOK, 100, &[PLAIN, PLAIN, r#"{"ClearAll":[]}"#, PLAIN], 2);
    let before = fs::read(&old).unwrap();
    let ink = |d: &Desk| d.ink_by_page(0)[17];
    let d = v.with(&[BOOK]);
    assert_eq!((ink(&d), d.ink_by_page(0).iter().sum::<usize>()), (2, 2));
    let points = |d: &Desk| {
        let (_, doc) = d.doc(0).unwrap();
        let stroke = doc.notes.as_ref().unwrap().strokes().next().unwrap().1;
        stroke.points[0]
    };
    assert_eq!(
        points(&d),
        (1400. - 24. - 2. * 660., 900. - 24. - 840., 0.5)
    );
    // The history of the old version goes on in both directions.
    drop(d);
    let mut d = v.open("Desks/机");
    d.redo();
    assert_eq!(ink(&d), 0);
    d.redo();
    assert_eq!(ink(&d), 1);
    for expected in [0, 2, 1, 0] {
        d.undo();
        assert_eq!(ink(&d), expected);
    }
    d.redo();
    drop(d);
    let d = v.open("Desks/机");
    assert_eq!((ink(&d), d.undo.len(), d.redo.len()), (1, 1, 3));
    drop(d);
    assert_eq!(fs::read(&old).unwrap(), before);
    // The old version was used once more.
    let db = rusqlite::Connection::open(&old).unwrap();
    db.execute(
        "INSERT INTO history VALUES(5,?1)",
        [PLAIN.replace("0.7", "0.8")],
    )
    .unwrap();
    db.execute("DELETE FROM history WHERE id IN (3,4)", [])
        .unwrap();
    db.execute("UPDATE history SET id=3 WHERE id=5", [])
        .unwrap();
    db.execute("UPDATE state SET cursor=3", []).unwrap();
    drop(db);
    assert_eq!(
        ink(&v.open("Desks/机")),
        2,
        "an undone line does not come back"
    );
    // Another PDF at this path has nothing to do with it.
    v.mv(BOOK, "Library/元.pdf");
    v.put(BOOK, "x");
    drop(v.with(&["Library/元.pdf"]));
    assert_eq!(v.open("Desks/机").ink_by_page(0), [0]);
}
#[test]
fn old_notebooks_with_uncertain_pages_wait_for_the_user() {
    let v = Vault::new();
    let old = v.old_notebook(BOOK, 90, &[PLAIN], 1);
    let mut d = v.with(&[BOOK]);
    assert_eq!((d.ink_by_page(0).iter().sum::<usize>(), d.lost(0)), (0, 1));
    d.choose(0, "手書き（1 本）をここに置く");
    assert_eq!((d.ink_by_page(0)[0], d.lost(0)), (1, 0));
    drop(d);
    assert_eq!(v.open("Desks/机").lost(0), 0);
    assert!(old.exists());

    // The other PC changed the order of the pages before this one was updated.
    let a = Vault::new();
    a.put(BOOK, "abc");
    let b = a.copy();
    let page = PLAIN.replace("1400.0", "30.0").replace("1420.0", "50.0");
    let page = page.replace("900.0", "30.0").replace("910.0", "40.0");
    b.old_notebook(BOOK, 3, &[&page], 1);
    let mut on_a = a.with(&[BOOK]);
    on_a.note(0, 1);
    a.put(BOOK, "cab");
    on_a.refresh();
    b.pull(&a, "Library");
    b.pull(&a, "Desks");
    on_a.save().unwrap();
    b.pull(&a, "Desks");
    let on_b = b.with(&[BOOK]);
    assert_eq!((on_b.ink_by_page(0), on_b.lost(0)), (vec![0, 0, 1], 1));
}
#[test]
fn an_old_card_waits_if_its_number_can_mean_two_pages() {
    let v = Vault::new();
    v.put(BOOK, "abc");
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    drop(d);
    let file = v.root.join("Desks/机/.bookmap.json");
    let mut desk = v.saved();
    desk["cards"][0].as_object_mut().unwrap().remove("at");
    let old = desk.to_string();
    fs::write(&file, &old).unwrap();
    let d = v.open("Desks/机");
    assert_eq!((d.is_lost(0), d.page(0)), (false, 1));
    drop(d);
    v.put(BOOK, "xabc");
    let mut d = v.open("Desks/机");
    assert!(d.is_lost(0));
    d.click(0, Action::Next);
    assert_eq!((d.is_lost(0), d.page(0)), (false, 2));
}
#[test]
fn a_damaged_file_is_reported_and_kept() {
    let a = Vault::new();
    let b = a.copy();
    let mut on_a = a.with(&[BOOK]);
    on_a.note(0, 1);
    b.pull(&a, "Desks");
    let mut on_b = b.with(&[BOOK]);
    on_b.note(0, 2);
    let ink = |v: &Vault, other: &Vault| {
        let mut found = vec![];
        for folder in fs::read_dir(v.root.join("Desks/.bookmap"))
            .unwrap()
            .flatten()
        {
            for file in fs::read_dir(folder.path()).unwrap().flatten() {
                let path = file.path().strip_prefix(&v.root).unwrap().to_owned();
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                if name.starts_with("ink-") && other.root.join(&path).exists() {
                    found.push(file.path());
                }
            }
        }
        assert_eq!(found.len(), 1);
        found.remove(0)
    };
    // The file of the other PC: the own ink still works.
    let theirs = ink(&b, &a);
    let damaged = "<<<<<<< HEAD\n{}\n=======\n{}\n>>>>>>> origin\n";
    fs::write(&theirs, damaged).unwrap();
    on_b.refresh();
    assert_eq!(on_b.ink_by_page(0)[1..3], [0, 1]);
    assert!(on_b.notice().contains("読めません"));
    on_b.note(0, 3);
    assert_eq!(fs::read_to_string(&theirs).unwrap(), damaged);
    // The own file: the ink goes to another one.
    let own = ink(&a, &a);
    fs::write(&own, damaged).unwrap();
    on_a.note(0, 4);
    on_a.refresh();
    assert_eq!((on_a.message.as_str(), on_a.ink_by_page(0)[4]), ("", 1));
    assert!(on_a.notice().contains("読めません"));
    assert_eq!(fs::read_to_string(&own).unwrap(), damaged);
    drop(on_a);
    let d = a.open("Desks/机");
    assert_eq!(d.ink_by_page(0)[1..5], [1, 0, 0, 1]);
}
#[test]
fn a_file_that_went_back_to_an_older_state_gets_the_ink_again() {
    let v = Vault::new();
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    let notes = v.copy();
    d.note(0, 2);
    v.pull(&notes, "Desks");
    d.note(0, 3);
    drop(d);
    assert_eq!(v.open("Desks/机").ink_by_page(0)[..4], [0, 1, 1, 1]);
}
#[test]
fn a_pdf_without_ink_leaves_no_notebook() {
    let v = Vault::new();
    drop(v.with(&[BOOK]));
    let folders = fs::read_dir(v.root.join("Desks/.bookmap"))
        .unwrap()
        .flatten();
    let names: Vec<_> = folders.map(|f| f.file_name()).collect();
    assert_eq!(names, ["layouts"]);
}

#[test]
fn the_names_of_pages_stay_the_same() {
    // Saved handwriting is found by these names. If a new MuPDF or a change of the fingerprint
    // gives other ones, the handwriting of every PDF loses its page.
    let v = Vault::new();
    v.put(BOOK, "ab-");
    let contents = Contents::read(&v.root.join(BOOK)).unwrap();
    let names = [
        "b571992b0cc6a39b",
        "57650fe958be1679",
        "blank-37a92540d70ca197",
    ];
    assert_eq!(contents.pages, names);
}
#[test]
fn the_document_id_tells_equal_pdfs_apart() {
    // quaderno-sync gives a copy that was made on the device its own ID.
    let with = |id: &str| {
        let state = format!("/QuadernoInkState([[1,\"{id}\",[],[]],\"x\"])");
        super::tests::book_with(&["", "", ""], &state)
    };
    let v = Vault::new();
    fs::write(v.root.join(BOOK), with("one")).unwrap();
    let mut d = v.with(&[BOOK]);
    d.note(0, 1);
    drop(d);
    v.mv(BOOK, "Library/one.pdf");
    fs::write(v.root.join("Library/two.pdf"), with("two")).unwrap();
    let d = v.with(&["Library/two.pdf", "Library/one.pdf"]);
    assert_eq!(d.ink_by_page(1), [0, 0, 0]);
    assert_eq!(d.ink_by_page(2), [0, 1, 0]);
    assert_eq!(d.notice(), "");
}

#[test]
fn a_rename_in_obsidian_tells_equal_pdfs_apart() {
    let v = Vault::new();
    let names = ["甲", "乙"].map(|n| format!("Library/{n}.pdf"));
    let moved = ["丙", "丁"].map(|n| format!("Library/{n}.pdf"));
    for (page, name) in names.iter().enumerate() {
        v.put(name, "---");
        let mut d = v.with(&[name]);
        d.note(page, page as i32);
    }
    let notebooks = fs::read_dir(v.root.join("Desks/.bookmap")).unwrap();
    for folder in notebooks.flatten().map(|f| f.path()) {
        let files = fs::read_dir(&folder).unwrap().flatten();
        let read = |f: fs::DirEntry| fs::read_to_string(f.path()).unwrap();
        let text: String = files.map(read).collect();
        for (from, to) in names.iter().zip(&moved) {
            if text.contains(from) {
                // This is what Book Map Links writes.
                let about = format!("{{\n  \"paths\": {{\n    \"{to}\": 2\n  }}\n}}");
                fs::write(folder.join("about-0123456789abcdef.json"), about).unwrap();
                v.mv(from, to);
            }
        }
    }
    fs::remove_file(v.root.join("Desks/机/.bookmap.json")).unwrap();
    let d = v.with(&[&moved[0], &moved[1]]);
    assert_eq!(
        (d.ink_by_page(0), d.ink_by_page(1)),
        (vec![1, 0, 0], vec![0, 1, 0])
    );
    assert_eq!(d.notice(), "");
}

#[test]
fn many_lines_go_to_files_that_stay_as_they_are() {
    let v = Vault::new();
    let mut d = v.with(&[BOOK]);
    let shown = |d: &Desk| d.ink_by_page(0)[2];
    for _ in 0..100 {
        d.note(0, 2);
    }
    let full = |v: &Vault| {
        let mut files = v.shared();
        files.retain(|path, _| path.to_str().unwrap().ends_with("-0.json"));
        files
    };
    let first = full(&v);
    assert_eq!(first.len(), 1);
    d.run(Command::ClearNotes(v.root.join(BOOK)));
    assert_eq!(shown(&d), 0);
    drop(d);
    let mut d = v.open("Desks/机");
    assert_eq!(shown(&d), 0);
    d.undo();
    d.undo();
    assert_eq!(shown(&d), 99);
    drop(d);
    assert_eq!(shown(&v.open("Desks/机")), 99);
    assert_eq!(full(&v), first);
}
