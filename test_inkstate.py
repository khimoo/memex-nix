from itertools import permutations
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import pymupdf

from inkmerge import Book
from inkstate import FIELD, State, exchange, initialize
from test_sync import draw, pdf


def edit(data, action):
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        action(doc[0])
        return doc.tobytes(garbage=3, deflate=True)


def erase(data):
    def clear(page):
        while page.first_annot:
            page.delete_annot(page.first_annot)
    return edit(data, clear)


def lines(data):
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        page = doc[0]
        page.get_pixmap()
        return sorted(a.vertices[0][0][1] for a in page.annots())


class Replicas(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.files = [Path(tmp.name, f"{n}.pdf") for n in range(3)]
        self.base = initialize(draw(pdf(), "A", 20))

    def sync(self, i, j, stop=None):
        paths = self.files[i], self.files[j]
        count = 0

        def write(side, expected, data):
            nonlocal count
            path = paths[side]
            self.assertEqual(path.read_bytes(), expected)
            tmp = path.with_suffix(".tmp")
            tmp.write_bytes(data)
            tmp.replace(path)
            count += 1
            if count == stop:
                raise ConnectionError

        exchange(*(p.read_bytes() for p in paths), write)
        return count

    def converge(self, order, expected):
        for i, j in (*order, order[0]):
            self.sync(i, j)
        states = []
        for path in self.files:
            data = path.read_bytes()
            self.assertEqual(lines(data), expected)
            states.append(State.read(Book(data, "test")))
        self.assertEqual(states[0], states[1])
        self.assertEqual(states[1], states[2])
        self.assertEqual(self.sync(0, 1), 0)

    def test_orders_and_interruptions(self):
        for order in permutations([(0, 1), (1, 2), (2, 0)]):
            for stop in (None, 1, 2, 3, 4):
                with self.subTest(order=order, stop=stop):
                    for i, path in enumerate(self.files):
                        start = erase(self.base) if i == 2 else self.base
                        path.write_bytes(draw(start, "same", 40 + 20*i))
                    if stop:
                        with self.assertRaises(ConnectionError):
                            self.sync(0, 1, stop)
                    self.converge(order, [40, 60, 80])

    def test_erase_after_disconnect(self):
        for stop in (1, 2, 3, 4):
            for actor in (0, 1):
                for i, path in enumerate(self.files):
                    path.write_bytes(draw(self.base, str(i), 40+i*20) if i < 2 else self.base)
                with self.assertRaises(ConnectionError):
                    self.sync(0, 1, stop)
                path = self.files[actor]
                remaining = sorted({40, 60} - set(lines(path.read_bytes())))
                path.write_bytes(erase(path.read_bytes()))
                self.converge([(1, 2), (2, 0), (0, 1)], remaining)

    def test_copy_before_checkpoint(self):
        dirty = draw(self.base, "copied", 60)
        for path in self.files:
            path.write_bytes(dirty)
        self.converge([(0, 1), (1, 2), (2, 0)], [20, 60])

    def test_restore_after_recorded_deletion(self):
        a, b, c = self.files
        a.write_bytes(erase(self.base))
        b.write_bytes(self.base)
        c.write_bytes(self.base)
        self.sync(0, 1)
        restored = draw(a.read_bytes(), "A", 20)
        a.write_bytes(restored)
        self.converge([(0, 2), (2, 1), (1, 0)], [20])
        state = State.read(Book(a.read_bytes(), "test"))
        self.assertEqual(len(state.dead), 1)

    def test_two_moves_and_delete(self):
        for i, path in enumerate(self.files):
            path.write_bytes(draw(erase(self.base), "A", 40+i*20) if i < 2 else erase(self.base))
        self.converge([(0, 1), (1, 2), (2, 0)], [40, 60])

    def test_render_preserves_other_pages_and_body(self):
        with pymupdf.open() as doc:
            for title in ("First", "Second"):
                page = doc.new_page()
                page.insert_text((25, 120), title)
            page.add_ink_annot([[(30, 40), (100, 70)]])
            base = initialize(doc.tobytes())

        def pixels(data, page, annots=True):
            with pymupdf.open(stream=data, filetype="pdf") as doc:
                return doc[page].get_pixmap(annots=annots).samples

        a, b, _ = self.files
        a.write_bytes(draw(base, "B", 50))
        b.write_bytes(draw(base, "C", 70))
        self.sync(0, 1)
        expected = draw(draw(base, "B", 50), "C", 70)
        for path in (a, b):
            result = path.read_bytes()
            self.assertEqual(pixels(result, 0), pixels(expected, 0))
            self.assertEqual(pixels(result, 0, False), pixels(base, 0, False))
            self.assertEqual(pixels(result, 1), pixels(base, 1))

    def test_existing_popup_stays_attached(self):
        def popup(page):
            page.first_annot.set_popup(pymupdf.Rect(150, 100, 250, 200))

        base = initialize(edit(draw(pdf(), "sample", 25), popup))
        a, b, _ = self.files
        a.write_bytes(base)
        b.write_bytes(draw(base, "new", 50))
        self.sync(0, 1)
        for path in (a, b):
            with pymupdf.open(path) as doc:
                page = doc[0]
                self.assertTrue(page.first_annot.has_popup)
            self.assertEqual(lines(path.read_bytes()), [25, 50])

    def test_reject_before_write(self):
        def strip(page):
            doc = page.parent
            doc.xref_set_key(doc.pdf_catalog(), FIELD, "null")

        for other in (initialize(pdf()), edit(self.base, strip),
                      edit(self.base, lambda page: page.add_text_annot((100, 100), "note")),
                      edit(self.base, lambda page: page.insert_text((30, 100), "changed"))):
            with self.assertRaises(ValueError):
                exchange(draw(self.base, "B", 80), other, lambda *_: self.fail("unexpected write"))
