import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import pymupdf

from device import Document
import exchange
from exchange import sync
from inkstate import identity, initialize, State
from inkmerge import Book


def pdf():
    with pymupdf.open() as doc:
        doc.new_page()
        return doc.tobytes()


def draw(data, name, y):
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        page = doc[0]
        line = page.add_ink_annot([[(10, y), (100, y)]])
        doc.xref_set_key(line.xref, "NM", f"({name})")
        return doc.tobytes()


def change(data, action):
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        action(doc)
        return doc.tobytes(garbage=3, deflate=True)


def insert(doc, number, title):
    page = doc.new_page(number)
    if title:
        page.insert_text((50, 50), title)


def add_ink(page, name, y=20):
    line = page.add_ink_annot([[(10, y), (100, y)]])
    page.parent.xref_set_key(line.xref, "NM", f"({name})")


def erase(page, name):
    page.delete_annot(next(a for a in page.annots() if a.info["id"] == name))


def note(doc):
    doc[0].add_text_annot((100, 100), "note")


def content(data):
    """List the text of each page, followed by the names of its ink."""
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        return [(page.get_text().strip(), *sorted(a.info["id"] for a in page.annots(types=[pymupdf.PDF_ANNOT_INK])))
                for page in doc]


class Paper:
    identity = "test"

    def __init__(self):
        self.docs = {}
        self.data = {}
        self.rev = 0

    def inventory(self):
        return self.docs.copy()

    def read(self, key):
        return self.data[key]

    def check(self, doc):
        if self.docs.get(doc.id) != doc:
            raise ValueError("changed")

    def write(self, key, path, data):
        self.rev += 1
        self.data[key] = data
        self.docs[key] = Document(key, path, str(self.rev))
        return self.docs[key]

    def create(self, path, data):
        return self.write(str(self.rev + 1), path, data)

    def rename(self, doc, path):
        self.check(doc)
        return self.write(doc.id, path, self.data[doc.id])

    def remove(self, doc):
        self.check(doc)
        del self.docs[doc.id]
        del self.data[doc.id]


class Sync(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        # Interruptions are simulated in this process, so waiting for the disk proves nothing.
        fsync = patch.object(exchange.os, "fsync")
        fsync.start()
        self.addCleanup(fsync.stop)
        root = Path(tmp.name)
        self.bag = root / "bag"
        self.bag.mkdir()
        self.cache = root / "state"
        self.cache.mkdir()
        self.paper = Paper()
        self.file = self.bag / "本.pdf"
        self.source = root / "原本.pdf"
        self.base = pdf()

    def run_sync(self, remove=False):
        sync(self.bag, self.cache, self.paper, remove)

    def link(self):
        self.source.write_bytes(self.base)
        self.file.symlink_to(os.path.relpath(self.source, self.bag))
        self.run_sync()
        self.base = self.source.read_bytes()
        self.assertIsNotNone(identity(self.base))

    def test_handwriting(self):
        self.link()
        self.source.write_bytes(draw(self.base, "pc", 10))
        self.paper.write("1", Path("本.pdf"), draw(self.base, "paper", 20))
        self.run_sync()
        merged = self.source.read_bytes()
        self.assertEqual(State.read(Book(merged, "PC")), State.read(Book(self.paper.read("1"), "端末")))
        with pymupdf.open(self.file) as doc:
            page = doc[0]
            self.assertEqual(sorted(a.info["id"] for a in page.annots()), ["paper", "pc"])
        revision = self.paper.rev
        self.run_sync()
        self.assertEqual(self.paper.rev, revision)

    def test_move_link_and_remove_on_device(self):
        self.link()
        new = Path("研究/資料.pdf")
        doc = self.paper.rename(self.paper.docs["1"], new)
        self.run_sync()
        self.assertFalse(os.path.lexists(self.file))
        self.assertEqual((self.bag / new).resolve(), self.source)
        self.paper.remove(doc)
        self.run_sync()
        self.assertFalse(os.path.lexists(self.bag / new))
        self.assertEqual(self.source.read_bytes(), self.base)

    def test_download_and_archive(self):
        doc = self.paper.create(Path("本.pdf"), self.base)
        self.run_sync()
        self.base = self.paper.read(doc.id)
        self.assertIsNotNone(identity(self.base))
        self.assertEqual(self.file.read_bytes(), self.base)
        self.paper.remove(self.paper.docs[doc.id])
        self.run_sync()
        self.assertFalse(self.file.exists())
        self.assertEqual(next((self.cache / "removed").rglob("*.pdf")).read_bytes(), self.base)

    def test_move_downloaded_note_to_library(self):
        self.paper.create(Path(self.file.name), self.base)
        self.run_sync()
        self.file.rename(self.source)
        self.file.symlink_to(self.source)
        self.run_sync()
        self.source.write_bytes(draw(self.source.read_bytes(), "line", 50))
        self.run_sync()
        self.assertIn((0, "line"), Book(self.paper.read("1"), "test").inks)
        self.paper.remove(self.paper.docs["1"])
        self.run_sync()
        self.assertTrue(self.source.exists())
        self.assertFalse(self.file.is_symlink())

    def test_reject_replacement_with_different_note(self):
        self.paper.create(Path(self.file.name), self.base)
        self.run_sync()
        self.file.rename(self.source)
        self.source.write_bytes(draw(self.source.read_bytes(), "other", 60))
        self.file.symlink_to(self.source)
        with self.assertRaisesRegex(ValueError, "リンク先"):
            self.run_sync()

    def test_local_rename_and_removal(self):
        self.file.write_bytes(self.base)
        self.run_sync()
        dest = self.file.rename(self.bag / "new.pdf")
        self.run_sync()
        self.assertEqual(self.paper.docs["1"].path, Path("new.pdf"))
        dest.unlink()
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertIn("1", self.paper.docs)
        self.run_sync(True)
        self.assertFalse(self.paper.docs)

    def test_delete_edit_conflict(self):
        self.link()
        self.file.unlink()
        remote = draw(self.base, "paper", 20)
        self.paper.write("1", Path("本.pdf"), remote)
        with self.assertRaises(ValueError):
            self.run_sync(True)
        self.assertEqual(self.paper.read("1"), remote)

    def test_no_common_base(self):
        self.file.write_bytes(self.base)
        remote = draw(self.base, "paper", 30)
        self.paper.create(Path("本.pdf"), remote)
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertEqual(self.file.read_bytes(), self.base)
        self.assertEqual(self.paper.read("1"), remote)

    def test_broken_link(self):
        self.link()
        self.source.unlink()
        with self.assertRaises(ValueError):
            self.run_sync(True)
        self.assertIn("1", self.paper.docs)

    def test_directory_link(self):
        (self.bag / "folder").symlink_to(self.cache)
        self.paper.create(Path("folder/state.pdf"), self.base)
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertFalse((self.cache / "state.pdf").exists())

    def test_edit_during_download(self):
        self.link()
        self.paper.write("1", Path("本.pdf"), draw(self.base, "paper", 20))
        edit = draw(self.base, "pc", 10)
        read = self.paper.read

        def change(key):
            self.source.write_bytes(edit)
            return read(key)

        self.paper.read = change
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertEqual(self.source.read_bytes(), edit)

    def test_restore_while_removing(self):
        self.link()
        self.file.unlink()
        read = self.paper.read

        def restore(key):
            self.file.write_bytes(self.base)
            return read(key)

        self.paper.read = restore
        with self.assertRaises(ValueError):
            self.run_sync(True)
        self.assertIn("1", self.paper.docs)

    def test_second_pc_and_stale_replica(self):
        self.base = draw(self.base, "A", 35)
        self.link()
        other = self.cache.parent / "second"
        state = self.cache.parent / "second-state"
        state.mkdir()
        sync(other, state, self.paper)
        stale = other / self.file.name
        stale.write_bytes(draw(stale.read_bytes(), "C", 60))
        with pymupdf.open(self.source) as doc:
            page = doc[0]
            page.delete_annot(page.first_annot)
            changed = doc.tobytes()
        self.source.write_bytes(draw(changed, "B", 45))
        self.run_sync()
        sync(other, state, self.paper)
        self.run_sync()
        for raw in [stale.read_bytes(), self.source.read_bytes(), self.paper.read("1")]:
            book = Book(raw, "test")
            self.assertEqual(set(book.inks), {(0, "B"), (0, "C")})
            self.assertEqual(len(State.read(book).dead), 1)
        self.assertFalse(list(self.cache.glob("*.pdf")))
        self.assertFalse(list(state.glob("*.pdf")))

    def test_interrupted_registration(self):
        self.file.write_bytes(self.base)
        self.paper.create(Path(self.file.name), self.base)
        with patch.object(self.paper, "write", side_effect=ConnectionError):
            with self.assertRaises(ConnectionError):
                self.run_sync()
        self.assertIsNotNone(identity(self.file.read_bytes()))
        self.run_sync()
        self.assertEqual(self.file.read_bytes(), self.paper.read("1"))

    def test_lost_ack_then_erase(self):
        self.link()
        self.source.write_bytes(draw(self.base, "pc", 40))
        self.paper.write("1", Path(self.file.name), draw(self.base, "q", 30))
        write = self.paper.write

        def disconnect(*args):
            write(*args)
            raise ConnectionError

        self.paper.write = disconnect
        with self.assertRaises(ValueError):
            self.run_sync()
        self.paper.write = write
        with pymupdf.open(self.source) as doc:
            page = doc[0]
            page.delete_annot(page.first_annot)
            changed = doc.tobytes()
        self.source.write_bytes(changed)
        self.run_sync()
        self.assertEqual(set(Book(self.paper.read("1"), "test").inks), {(0, "q")})

    def test_missing_state_after_registration(self):
        self.link()
        untagged = draw(pdf(), "other", 30)
        self.source.write_bytes(untagged)
        with self.assertRaises(ValueError):
            self.run_sync()
        self.assertEqual(self.source.read_bytes(), untagged)
        self.assertEqual(self.paper.read("1"), self.base)

    def test_device_copy_keeps_its_own_ink(self):
        self.link()
        copy = self.paper.create(Path("別冊.pdf"), draw(self.base, "copy", 40))
        self.source.write_bytes(draw(self.base, "original", 20))
        self.run_sync()
        local = self.bag / copy.path
        self.assertFalse(local.is_symlink())
        self.assertEqual(local.read_bytes(), self.paper.read(copy.id))
        self.assertNotEqual(identity(local.read_bytes()), identity(self.base))
        self.assertEqual(set(Book(local.read_bytes(), "copy").inks), {(0, "copy")})
        self.assertEqual(set(Book(self.source.read_bytes(), "original").inks), {(0, "original")})
        revision = self.paper.rev
        self.run_sync()
        self.assertEqual(self.paper.rev, revision)

    def test_first_sync_cannot_choose_original(self):
        self.link()
        self.paper.create(Path("別冊.pdf"), self.base)
        state = self.cache / "new"
        state.mkdir()
        other = self.bag.parent / "other"
        revision = self.paper.rev
        with self.assertRaisesRegex(ValueError, "複製元"):
            sync(other, state, self.paper)
        self.assertEqual(self.paper.rev, revision)
        self.assertFalse(list(other.iterdir()))
        self.run_sync()
        sync(other, state, self.paper)
        self.assertEqual(len({identity(f.read_bytes()) for f in other.iterdir()}), 2)

    def test_reupload_new_entry_and_path(self):
        self.link()
        self.paper.remove(self.paper.docs["1"])
        new = self.paper.create(Path("別名.pdf"), draw(self.base, "paper", 10))
        self.run_sync()
        self.assertEqual((self.bag / new.path).resolve(), self.source)
        self.assertEqual(identity(self.source.read_bytes()), identity(self.base))
        self.assertIn((0, "paper"), Book(self.source.read_bytes(), "PC").inks)
        self.run_sync()
        self.assertEqual(list(self.paper.docs), [new.id])

    def test_recover_copy_after_lost_ack(self):
        self.link()
        copy = self.paper.create(Path("別冊.pdf"), self.base)
        write = self.paper.write

        def disconnect(*args):
            write(*args)
            raise ConnectionError

        self.paper.write = disconnect
        with self.assertRaises(ConnectionError):
            self.run_sync()
        self.paper.write = write
        changed = self.paper.read(copy.id)
        self.assertNotEqual(identity(changed), identity(self.base))
        self.run_sync()
        self.assertEqual((self.bag / copy.path).read_bytes(), changed)
        self.assertEqual(self.source.read_bytes(), self.base)

    def test_link_by_id_and_download_unmatched(self):
        self.link()
        library = self.bag.parent / "資料"
        library.mkdir()
        target = library / "別名.pdf"
        target.write_bytes(draw(self.base, "pc", 10))
        self.paper.create(Path("ノート.pdf"), pdf())
        state = self.cache / "new"
        state.mkdir()
        other = self.bag.parent / "other"
        extra = library / "重複.pdf"
        extra.write_bytes(self.base)
        with self.assertRaisesRegex(ValueError, "候補が複数"):
            sync(other, state, self.paper, link_roots=[library])
        self.assertFalse(list(other.iterdir()))
        extra.unlink()
        sync(other, state, self.paper, link_roots=[library])
        self.assertEqual((other / self.file.name).resolve(), target)
        self.assertFalse((other / "ノート.pdf").is_symlink())
        self.assertIn((0, "pc"), Book(self.paper.read("1"), "端末").inks)

    def test_duplicate_local_id(self):
        self.link()
        (self.bag / "別冊.pdf").write_bytes(self.base)
        with self.assertRaisesRegex(ValueError, "同じ文書 ID"):
            self.run_sync()
        self.assertEqual(list(self.paper.docs), ["1"])

    def test_unknown_broken_link(self):
        self.link()
        (self.bag / "別冊.pdf").symlink_to("無い.pdf")
        with self.assertRaisesRegex(ValueError, "リンク先がありません  別冊"):
            self.run_sync()
        self.assertEqual(list(self.paper.docs), ["1"])

    def library(self):
        """A linked original in a searched folder, already synchronized."""
        self.shelf = self.bag.parent / "Library"
        self.shelf.mkdir()
        self.source = self.shelf / "原本.pdf"
        self.link()
        self.moved = self.shelf / "数学/改名.pdf"
        self.moved.parent.mkdir()

    def search(self, remove=False):
        sync(self.bag, self.cache, self.paper, remove, [self.shelf])

    def assert_held(self, message, remove=False):
        """The sync stops with the link, the original and the device left as they were."""
        def snapshot():
            files = {p: os.readlink(p) if p.is_symlink() else p.read_bytes()
                     for top in (self.bag, self.shelf) for p in top.rglob("*")
                     if p.is_symlink() or p.is_file()}
            return files, self.paper.docs.copy(), self.paper.data.copy()
        before = snapshot()
        with self.assertRaisesRegex(ValueError, message):
            self.search(remove)
        self.assertEqual(snapshot(), before)

    def test_repair_after_move_keeps_both_inks(self):
        self.library()
        self.source.rename(self.moved)
        self.moved.write_bytes(draw(self.base, "pc", 10))
        self.paper.write("1", Path("本.pdf"), draw(self.base, "paper", 20))
        self.search()
        self.assertEqual(os.readlink(self.file), "../Library/数学/改名.pdf")
        self.assertEqual(set(Book(self.moved.read_bytes(), "PC").inks), {(0, "pc"), (0, "paper")})
        self.assertEqual(set(Book(self.paper.read("1"), "端末").inks), {(0, "pc"), (0, "paper")})
        self.assertFalse(self.source.exists())
        revision = self.paper.rev
        self.run_sync()
        self.assertEqual(self.paper.rev, revision)
        again = self.moved.rename(self.shelf / "再移動.pdf")
        self.search()
        self.assertEqual(self.file.resolve(), again)

    def test_repair_with_device_rename(self):
        self.library()
        self.source.rename(self.moved)
        self.paper.rename(self.paper.docs["1"], Path("研究/端末名.pdf"))
        self.search()
        self.assertFalse(os.path.lexists(self.file))
        self.assertEqual((self.bag / "研究/端末名.pdf").resolve(), self.moved)

    def test_repair_on_second_pc_waits_for_arrival(self):
        self.library()
        state = self.cache.parent / "second-state"
        state.mkdir()
        shelf = self.cache.parent / "second-library"
        shelf.mkdir()
        old = shelf / "原本.pdf"
        old.write_bytes(self.base)
        bag = self.cache.parent / "second"
        sync(bag, state, self.paper, link_roots=[shelf])
        self.source.rename(self.moved)
        self.moved.write_bytes(draw(self.base, "A", 10))
        self.search()

        old.unlink()
        link = bag / self.file.name
        text = os.readlink(link)
        pointer = shelf / "改名.pdf"
        pointer.write_text("/annex/objects/SHA256E-s1--0.pdf\n")
        with self.assertRaisesRegex(ValueError, "見つかりません"):
            sync(bag, state, self.paper, True, [shelf])
        self.assertEqual(os.readlink(link), text)
        self.assertEqual(list(self.paper.docs), ["1"])

        pointer.write_bytes(draw(self.base, "B", 20))
        sync(bag, state, self.paper, link_roots=[shelf])
        self.assertEqual(link.resolve(), pointer)
        self.search()
        for data in (pointer.read_bytes(), self.moved.read_bytes(), self.paper.read("1")):
            self.assertEqual(set(Book(data, "test").inks), {(0, "A"), (0, "B")})

    def test_hold_repair_without_single_match(self):
        self.library()
        self.source.unlink()
        self.assert_held("見つかりません", True)
        self.moved.write_bytes(pdf())
        self.assert_held("見つかりません")
        self.moved.write_bytes(self.base)
        extra = self.shelf / "複製.pdf"
        extra.write_bytes(self.base)
        self.assert_held("一つに決められません")
        extra.unlink()
        placed = self.bag / "手元.pdf"
        placed.write_bytes(self.base)
        self.assert_held("一つに決められません")
        placed.unlink()
        placed.symlink_to(self.moved)
        self.assert_held("一つに決められません")
        placed.unlink()
        self.search()
        self.assertEqual(self.file.resolve(), self.moved)

    def test_hold_repair_of_different_body_with_same_id(self):
        self.library()
        self.source.rename(self.moved)
        with pymupdf.open(stream=self.base, filetype="pdf") as doc:
            doc[0].insert_text((50, 50), "other")
            self.moved.write_bytes(doc.tobytes())
        self.assert_held("本文")

    def test_hold_repair_after_device_removal(self):
        self.library()
        self.source.rename(self.moved)
        self.paper.remove(self.paper.docs["1"])
        self.assert_held("端末の文書", True)

    def test_hold_repair_of_replaced_link(self):
        self.library()
        self.source.rename(self.moved)
        self.file.unlink()
        self.file.symlink_to("../別の場所.pdf")
        self.assert_held("リンク先が変わりました")

    def test_held_repair_does_not_stop_other_documents(self):
        self.library()
        other = self.bag / "ノート.pdf"
        other.write_bytes(pdf())
        self.search()
        self.source.unlink()
        other.write_bytes(draw(other.read_bytes(), "pc", 10))
        with self.assertRaisesRegex(ValueError, "見つかりません"):
            self.search()
        key = next(k for k, d in self.paper.docs.items() if d.path == Path("ノート.pdf"))
        self.assertIn((0, "pc"), Book(self.paper.read(key), "端末").inks)

    def test_keep_link_retargeted_during_device_read(self):
        self.library()
        self.source.rename(self.moved)
        read = self.paper.read

        def retarget(key):
            self.file.unlink()
            self.file.symlink_to("../別の場所.pdf")
            return read(key)

        with patch.object(self.paper, "read", retarget):
            with self.assertRaisesRegex(ValueError, "リンク先が変わりました"):
                self.search()
        self.assertEqual(os.readlink(self.file), "../別の場所.pdf")
        self.assertEqual(self.moved.read_bytes(), self.base)

    def test_keep_file_placed_during_repair(self):
        self.library()
        self.source.rename(self.moved)
        move = exchange.move
        original = os.readlink(self.file)

        def replace(source, target, *flag):
            if target == self.file and os.readlink(self.file) == original:
                self.file.unlink()
                self.file.write_bytes(b"mine")
            move(source, target, *flag)

        with patch.object(exchange, "move", replace):
            with self.assertRaisesRegex(ValueError, "リンク先が変わりました"):
                self.search()
        self.assertEqual(self.file.read_bytes(), b"mine")
        self.assertEqual(list(self.bag.iterdir()), [self.file])

    def test_resume_repair_from_every_interruption(self):
        class Crash(BaseException):
            pass

        def interrupted(stop, after):
            """Run a sync that dies around its stop-th write; tell whether it died."""
            count = 0

            def wrap(call):
                def run(*args, **kwargs):
                    nonlocal count
                    count += 1
                    mine = count
                    if mine == stop and not after:
                        raise Crash
                    result = call(*args, **kwargs)
                    if mine == stop:
                        raise Crash
                    return result
                return run

            with (patch.object(exchange, "move", wrap(exchange.move)),
                  patch.object(exchange, "atomic", wrap(exchange.atomic)),
                  patch.object(Path, "symlink_to", wrap(Path.symlink_to)),
                  patch.object(Path, "unlink", wrap(Path.unlink))):
                try:
                    self.search()
                except Crash:
                    return True
            return False

        self.library()
        here = self.source
        stops = 0
        for after in (False, True):
            stop = 1
            while True:
                here = here.rename(self.shelf / f"{after}-{stop}.pdf")
                died = interrupted(stop, after)
                # The original can move again before the next run.
                here = here.rename(self.shelf / f"{after}-{stop}-again.pdf")
                self.search()
                with self.subTest(stop=stop, after=after):
                    self.assertEqual(self.file.resolve(), here)
                    self.assertEqual(list(self.bag.iterdir()), [self.file])
                    self.assertEqual([p.name for p in self.cache.iterdir()], ["state.json"])
                    self.assertEqual(self.paper.read("1"), self.base)
                if not died:
                    break
                stops += 1
                stop += 1
        self.assertGreaterEqual(stops, 18)

    def book(self, *titles, ink=()):
        """Link an original with one page per title, already synchronized."""
        with pymupdf.open() as doc:
            for title in titles:
                doc.new_page().insert_text((50, 50), title)
            for number, name in ink:
                add_ink(doc[number], name)
            self.base = doc.tobytes()
        self.link()

    def edit(self, *actions):
        """Edit the PC and the device copy, each starting from what it has now."""
        pc, device = (change(data, action) if action else data for action, data in
                      zip(actions, (self.source.read_bytes(), self.paper.read("1"))))
        if pc != self.source.read_bytes():
            self.source.write_bytes(pc)
        if device != self.paper.read("1"):
            self.paper.write("1", Path("本.pdf"), device)

    def assert_synced(self, *expected):
        for data in (self.source.read_bytes(), self.paper.read("1")):
            self.assertEqual(content(data), list(expected))
        revision, data = self.paper.rev, self.source.read_bytes()
        self.run_sync()
        self.assertEqual((self.paper.rev, self.source.read_bytes()), (revision, data))

    def assert_conflict(self, message="競合"):
        before = self.source.read_bytes(), self.paper.data.copy()
        with self.assertRaisesRegex(ValueError, message):
            self.run_sync()
        self.assertEqual((self.source.read_bytes(), self.paper.data), before)

    def test_page_changes_on_one_side(self):
        cases = {
            "append": (lambda doc: insert(doc, 2, "new"), [("a", "x"), ("b", "y"), ("new",)]),
            "insert": (lambda doc: insert(doc, 0, "new"), [("new",), ("a", "x"), ("b", "y")]),
            "remove": (lambda doc: doc.delete_page(0), [("b", "y")]),
            "reorder": (lambda doc: doc.move_page(0), [("b", "y"), ("a", "x")]),
            "both": (lambda doc: (doc.delete_page(0), insert(doc, 1, "new")), [("b", "y"), ("new",)]),
            "insert and draw": (lambda doc: (insert(doc, 0, "new"), add_ink(doc[0], "z"), add_ink(doc[1], "w")),
                                [("new", "z"), ("a", "w", "x"), ("b", "y")]),
        }
        for name, (action, expected) in cases.items():
            for side in (0, 1):
                with self.subTest(name, side=side):
                    self.doCleanups()
                    self.setUp()
                    self.book("a", "b", ink=[(0, "x"), (1, "y")])
                    old = identity(self.base)
                    self.edit(*((action, None) if side == 0 else (None, action)))
                    self.run_sync()
                    self.assert_synced(*expected)
                    self.assertEqual(identity(self.source.read_bytes()), old)
                    kept = [p.read_bytes() for p in (self.cache / "removed").rglob("*.pdf")]
                    lost = side == 1 and name in ("remove", "both")
                    self.assertEqual(kept, [self.base] if lost else [])

    def test_text_annotation_on_one_side(self):
        for actions in ((note, None), (None, note)):
            self.doCleanups()
            self.setUp()
            self.book("a")
            self.edit(*actions)
            self.run_sync()
            for data in (self.source.read_bytes(), self.paper.read("1")):
                self.assertEqual(len(Book(data, "test").others[0]), 2)

    def test_insert_pages_while_other_side_draws(self):
        def pages(doc):
            insert(doc, 0, "new")
            insert(doc, 2, "mid")
            add_ink(doc[0], "p")
            add_ink(doc[3], "q")

        def ink(doc):
            erase(doc[0], "x")
            add_ink(doc[0], "r", 80)
            add_ink(doc[1], "q", 90)

        for actions in ((pages, ink), (ink, pages)):
            self.doCleanups()
            self.setUp()
            self.book("a", "b", ink=[(0, "x"), (1, "y")])
            self.edit(*actions)
            self.run_sync()
            for data in (self.source.read_bytes(), self.paper.read("1")):
                state = State.read(Book(data, "test"))
                # Both sides named a stroke "q", so one of them gets a new name.
                self.assertEqual([len(p) - 1 for p in content(data)], [1, 1, 0, 3])
                self.assertEqual(content(data)[1], ("a", "r"))
                self.assertEqual(len(state.live), 5)
            revision = self.paper.rev
            self.run_sync()
            self.assertEqual(self.paper.rev, revision)

    def test_insert_between_blank_pages(self):
        # The ink already on a blank page tells it apart from the new one.
        self.book("", "", ink=[(0, "x"), (1, "y")])
        self.edit(lambda doc: insert(doc, 1, ""), lambda doc: add_ink(doc[1], "z"))
        self.run_sync()
        self.assert_synced(("", "x"), ("",), ("", "y", "z"))

    def test_hold_when_blank_page_is_ambiguous(self):
        self.book("", "b")
        self.edit(lambda doc: insert(doc, 0, ""), lambda doc: add_ink(doc[0], "z"))
        self.assert_conflict("一つに決められません")

    def test_ambiguity_away_from_ink_does_not_hold(self):
        self.book("", "b")
        self.edit(lambda doc: insert(doc, 0, ""), lambda doc: add_ink(doc[1], "z"))
        self.run_sync()
        self.assert_synced(("",), ("",), ("b", "z"))

    def test_hold_when_page_was_duplicated(self):
        for action in (lambda doc: add_ink(doc[0], "z"), lambda doc: erase(doc[0], "x")):
            self.doCleanups()
            self.setUp()
            self.book("a", ink=[(0, "x")])

            def duplicate(doc):
                insert(doc, 1, "a")
                add_ink(doc[1], "x")

            self.edit(duplicate, action)
            self.assert_conflict("一つに決められません")

    def test_hold_concurrent_page_changes(self):
        draw_a = lambda doc: add_ink(doc[0], "z")
        for actions in ((lambda doc: insert(doc, 0, "p"), lambda doc: insert(doc, 2, "q")),
                        (lambda doc: doc.delete_page(0), draw_a),
                        (lambda doc: doc.move_page(0), draw_a),
                        (lambda doc: (doc.delete_page(1), insert(doc, 1, "q")), draw_a),
                        (lambda doc: insert(doc, 0, "p"), note),
                        (note, draw_a)):
            for pair in (actions, actions[::-1]):
                self.doCleanups()
                self.setUp()
                self.book("a", "b")
                self.edit(*pair)
                self.assert_conflict()

    def test_hold_when_blank_pages_shifted(self):
        # The page count and the pages look the same, but the ink tells they moved.
        def replace(doc):
            doc.delete_page(1)
            insert(doc, 2, "")

        for action in (lambda doc: add_ink(doc[2], "z"), lambda doc: erase(doc[2], "c")):
            for actions in ((replace, action), (action, replace)):
                self.doCleanups()
                self.setUp()
                self.book("", "", "", ink=[(0, "a"), (1, "b"), (2, "c")])
                self.edit(*actions)
                self.assert_conflict()
        self.doCleanups()
        self.setUp()
        self.book("", "", "", ink=[(0, "a"), (1, "b"), (2, "c")])
        self.edit(None, replace)
        self.run_sync()
        self.assert_synced(("", "a"), ("", "c"), ("",))

    def test_same_pages_added_on_both_sides(self):
        self.book("a", ink=[(0, "x")])
        added = change(self.base, lambda doc: insert(doc, 0, "new"))
        self.source.write_bytes(change(added, lambda doc: add_ink(doc[1], "p")))
        self.paper.write("1", Path("本.pdf"), change(added, lambda doc: add_ink(doc[0], "q")))
        self.run_sync()
        self.assert_synced(("new", "q"), ("a", "p", "x"))

    def test_hold_older_copy(self):
        self.book("a", "b")
        self.edit(None, lambda doc: insert(doc, 1, "new"))
        self.run_sync()
        self.source.write_bytes(self.base)
        self.assert_conflict("古い")
        self.source.write_bytes(change(self.base, lambda doc: add_ink(doc[0], "z")))
        self.assert_conflict("古い")

    def test_hold_unrelated_document(self):
        self.book("a")
        for data in (pdf(), initialize(change(pdf(), lambda doc: insert(doc, 1, "a")))):
            self.source.write_bytes(data)
            self.assert_conflict("")
            self.source.write_bytes(self.base)
            self.paper.data["1"] = data
            self.paper.docs["1"] = Document("1", Path("本.pdf"), str(id(data)))
            self.assert_conflict("")
            self.paper.write("1", Path("本.pdf"), self.base)
            self.run_sync()

    def test_page_changes_reach_other_pc(self):
        self.book("a", "b", ink=[(0, "x"), (1, "y")])
        other = self.cache.parent / "second"
        state = self.cache.parent / "second-state"
        state.mkdir()
        sync(other, state, self.paper)
        copy = other / self.file.name
        self.edit(lambda doc: insert(doc, 0, "new"), None)
        self.run_sync()
        self.edit(None, lambda doc: insert(doc, 2, "mid"))
        self.run_sync()
        # The second PC still has the two original pages.
        copy.write_bytes(change(copy.read_bytes(), lambda doc: (erase(doc[1], "y"), add_ink(doc[1], "z"))))
        sync(other, state, self.paper)
        self.run_sync()
        expected = ("new",), ("a", "x"), ("mid",), ("b", "z")
        self.assertEqual(content(copy.read_bytes()), list(expected))
        self.assert_synced(*expected)
        # A removed page stays removed, and its old copy on the other PC does not return.
        self.edit(lambda doc: doc.delete_page(0), None)
        self.run_sync()
        sync(other, state, self.paper)
        self.run_sync()
        self.assertEqual(content(copy.read_bytes()), list(expected[1:]))
        self.assert_synced(*expected[1:])

    def test_state_from_before_page_layouts(self):
        self.book("a", "b")

        def forget():
            state = json.loads(self.cache.joinpath("state.json").read_text())
            for link in state["links"].values():
                for key in ("layout", "marks", "pending"):
                    del link[key]
            self.cache.joinpath("state.json").write_text(json.dumps(state))

        forget()
        self.edit(None, lambda doc: insert(doc, 0, "new"))
        self.run_sync()
        self.assert_synced(("new",), ("a",), ("b",))
        forget()
        pages, ink = lambda doc: insert(doc, 0, "more"), lambda doc: add_ink(doc[1], "z")
        saved = self.source.read_bytes(), self.paper.read("1")
        self.edit(pages, ink)
        self.assert_conflict()
        self.source.write_bytes(saved[0])
        self.paper.write("1", Path("本.pdf"), saved[1])
        self.run_sync()
        self.edit(pages, ink)
        self.run_sync()
        self.assert_synced(("more",), ("new",), ("a", "z"), ("b",))

    def test_resume_page_changes_from_every_interruption(self):
        pages = lambda doc: insert(doc, 0, "new")
        ink = lambda doc: add_ink(doc[1], "z")
        cases = [((pages, None), [("new",), ("a", "x"), ("b",)]),
                 ((None, pages), [("new",), ("a", "x"), ("b",)]),
                 ((lambda doc: doc.delete_page(1), None), [("a", "x")]),
                 ((None, lambda doc: doc.delete_page(1)), [("a", "x")]),
                 ((pages, ink), [("new",), ("a", "x"), ("b", "z")]),
                 ((ink, pages), [("new",), ("a", "x"), ("b", "z")])]
        stops = 0
        for number, (actions, expected) in enumerate(cases):
            for after in (False, True):
                # A page added to a finished copy before the retry must also survive.
                for later in (False, True):
                    stop = 0
                    while True:
                        self.doCleanups()
                        self.setUp()
                        self.book("a", "b", ink=[(0, "x")])
                        self.edit(*actions)
                        died = self.interrupt(stop, after)
                        result = expected
                        if later and content(self.source.read_bytes()) == expected:
                            self.edit(lambda doc: insert(doc, len(doc), "later"), None)
                            result = [*expected, ("later",)]
                        with self.subTest(case=number, stop=stop, after=after, later=later):
                            self.run_sync()
                            self.assert_synced(*result)
                        if not died:
                            break
                        stops += 1
                        stop += 1
        self.assertGreater(stops, 40)

    def interrupt(self, stop, after):
        """Run a sync that dies around one of its writes; tell whether it died."""
        class Crash(BaseException):
            pass

        count = 0

        def wrap(call):
            def run(*args):
                nonlocal count
                mine, count = count, count + 1
                if mine == stop and not after:
                    raise Crash
                result = call(*args)
                if mine == stop:
                    raise Crash
                return result
            return run

        with (patch.object(exchange, "atomic", wrap(exchange.atomic)),
              patch.object(self.paper, "write", wrap(self.paper.write))):
            try:
                self.run_sync()
            except Crash:
                return True
        return False

    def test_repair_moved_original_after_device_adds_page(self):
        self.library()
        self.source.rename(self.moved)
        self.paper.write("1", Path("本.pdf"), change(self.base, lambda doc: insert(doc, 1, "new")))
        self.search()
        self.assertEqual(self.file.resolve(), self.moved)
        self.assertEqual(content(self.moved.read_bytes()), [("",), ("new",)])

    def test_wrong_device(self):
        self.link()
        self.paper.identity = "other"
        with self.assertRaises(ValueError):
            self.run_sync()


if __name__ == "__main__":
    unittest.main()
