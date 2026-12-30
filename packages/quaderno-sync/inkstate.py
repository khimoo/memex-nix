"""Two-phase exchange of one PDF. Callers must serialize edits and writes."""

from collections import Counter, defaultdict
from dataclasses import dataclass
from hashlib import sha256
from itertools import chain
import json
from uuid import UUID, uuid4, uuid5

import pymupdf
from pymupdf import mupdf as pdf

from inkmerge import Book, Comparison, INHERITED, entries, text

FIELD = "QuadernoInkState"
PAGES = "pages-"


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(value):
    return sha256(encode(value).encode()).hexdigest()


def strokes(book):
    if not book.pages:
        raise ValueError("ページのない PDF です")
    if book.doc.get_sigflags() > 0:
        raise ValueError("署名のあるPDFは対象外です")
    found = {}
    for number, page in enumerate(book.doc):
        for ink in page.annots(types=[pymupdf.PDF_ANNOT_INK]):
            key = number, ink.info["id"]
            if key not in book.inks or not ink.vertices:
                raise ValueError("識別情報または座標のない線があります")
            if entries(book.inks[key]).keys() & {"IRT", "OC", "StructParent"}:
                raise ValueError("関連オブジェクトのある線は対象外です")
            found[key] = encode([ink.vertices, ink.colors, ink.border, ink.opacity, ink.info["content"]])
    if found.keys() != book.inks.keys():
        raise ValueError("読み取れない線があります")
    return found


def stroke_hash(number, stroke):
    # Equal to the digest of a list that starts with the page number.
    return sha256(f"[{number},{stroke[1:]}".encode()).hexdigest()


def inspect(book):
    return {key: stroke_hash(key[0], stroke) for key, stroke in strokes(book).items()}


@dataclass
class State:
    document: str
    live: dict
    # Tombstones of erased ink, and a mark "pages-GENERATION-LAYOUT" for each page layout
    # that replaced another. A copy that lacks a mark is older than that change.
    # Older versions of this tool carry the marks along like any other tombstone.
    dead: set

    @property
    def marks(self):
        return {sid for sid in self.dead if sid.startswith(PAGES)}

    @property
    def known(self):
        return self.dead | {sid for sid, _ in self.live.values()}

    def generation(self):
        return max((int(mark.split("-")[1]) for mark in self.marks), default=0)

    def fits(self, found, layout, base):
        """Whether the recorded page numbers still describe this copy.

        Only a copy without marks needs base, the layout it had when it was last matched.
        """
        marks = self.marks
        recorded = page_mark(self.generation(), layout) in marks if marks else layout == base
        # Blank pages look alike, so ink that changed pages is the only trace of a new order.
        return recorded and not shifted(self, found)

    def follows(self, other):
        """Whether this state includes everything recorded in the other one."""
        return self.dead >= other.dead and self.known >= other.known

    def payload(self):
        return [1, self.document, sorted([*k, *v] for k, v in self.live.items()), sorted(self.dead)]

    @classmethod
    def read(cls, book):
        return cls.from_pdf(book.doc)

    @classmethod
    def from_pdf(cls, doc):
        kind, raw = doc.xref_get_key(doc.pdf_catalog(), FIELD)
        if kind != "string":
            raise ValueError("同期情報がありません")
        payload, checksum = json.loads(raw)
        version, document, rows, dead = payload
        live = {(n, nm): (sid, h) for n, nm, sid, h in rows}
        ids = {sid for sid, h in live.values()}
        if (version != 1 or digest(payload) != checksum or not document
                or len(ids) != len(rows) or ids.intersection(dead)):
            raise ValueError("同期情報が不正です")
        return cls(document, live, set(dead))

    def save(self, book):
        doc = book.doc
        payload = self.payload()
        doc.xref_set_key(doc.pdf_catalog(), FIELD, pymupdf.get_pdf_str(encode([payload, digest(payload)])))
        data = doc.tobytes()
        check = Book(data, "保存後")
        if State.read(check) != self or inspect(check) != {k: v[1] for k, v in self.live.items()}:
            raise ValueError("保存後の線が一致しません")
        return data


def initialize(data):
    """Initialize once, before distributing copies of the PDF."""
    book = Book(data, "原本")
    if book.doc.xref_get_key(book.doc.pdf_catalog(), FIELD)[0] != "null":
        raise ValueError("初期化済みです")
    return fresh_state(book)


def fork(data, expected):
    book = Book(data, "複製")
    if State.read(book).document != expected:
        raise ValueError("複製元の文書 ID が変わりました")
    return fresh_state(book)


def fresh_state(book):
    live = {k: (uuid4().hex, h) for k, h in inspect(book).items()}
    return State(uuid4().hex, live, set()).save(book)


@dataclass
class Synced:
    """What the caller recorded when the two copies last matched."""
    clean: tuple[bool, bool]  # Whether each copy is still exactly as this tool wrote it.
    layout: list | None
    marks: set


def same_strokes(before, found):
    """Pair recorded ink with identical ink on any page, in page order."""
    copies = defaultdict(list)
    names = defaultdict(dict)
    for number, nm in sorted(found):
        stroke = found[number, nm]
        copies[nm, stroke].append(number)
        names[nm][number] = stroke
    offset = 0
    for (number, nm), (_, h) in sorted(before.live.items()):
        strokes = names[nm]
        # Many pages can use the same names. Ink usually stays or moves along with its neighbours.
        likely = [n for n in (number, number + offset) if n in strokes]
        for n in chain(likely, strokes):
            if stroke_hash(number, strokes[n]) == h:
                offset = n - number
                for new in copies[nm, strokes[n]]:
                    yield (number, nm), (new, nm)
                break


def shifted(before, found):
    """Whether recorded ink left its page and appeared on another one."""
    pages = defaultdict(set)
    for (i, nm), (j, _) in same_strokes(before, found):
        pages[i, nm].add(j)
    return any(i not in places for (i, _), places in pages.items())


def page_mark(generation, layout):
    return f"{PAGES}{generation:06d}-{digest(layout)[:32]}"


def update(found, before, layout, base):
    """Record the current ink and page layout of one copy."""
    if before.fits(found, layout, base):
        return prepare(found, before)
    # Follow the ink to its new page, so that other PCs still recognise it.
    live = {}
    dead = before.dead.copy()
    moved = set()
    for old, new in same_strokes(before, found):
        if old not in moved and new not in live:
            moved.add(old)
            live[new] = before.live[old][0], stroke_hash(new[0], found[new])
    dead.update(sid for key, (sid, _) in before.live.items() if key not in moved)
    current = prepare(found, State(before.document, live, dead))
    current.dead.add(page_mark(before.generation() + 1, layout))
    return current


def prepare(found, before):
    live = {}
    dead = before.dead.copy()
    # A PDF copied before the next sync can carry the same unrecorded stroke
    # to two PCs. Include the prior state so a later redraw has a fresh ID.
    version = digest(before.payload())
    for key, stroke in found.items():
        h = stroke_hash(key[0], stroke)
        old = before.live.get(key)
        if old and old[1] == h:
            live[key] = old
        else:
            sid = uuid5(UUID(before.document), encode([version, key, h])).hex
            live[key] = sid, h
    dead.update(sid for k, (sid, h) in before.live.items() if live.get(k) != (sid, h))
    return State(before.document, live, dead)


def compatible(a, b, pages=None):
    """Compare everything but ink. pages[i] is the page of b that matches page i of a."""
    if pages is None:
        if len(a.pages) != len(b.pages):
            raise ValueError("ページ数が異なります")
        pages = range(len(b.pages))
    matched = [b.pages[j] for j in pages]
    match = Comparison(a.pages, matched)
    for i, (p, q, j) in enumerate(zip(a.pages, matched, pages)):
        if (len(a.others[i]) != len(b.others[j])
                or not all(map(match.same, a.others[i], b.others[j]))):
            raise ValueError(f"{i+1}ページの手書き以外の注釈が異なります")
        if not (match.fields(p, q, ("Parent", "Annots", *INHERITED))
                and all(match.same(pdf.pdf_dict_gets_inheritable(p, k),
                                   pdf.pdf_dict_gets_inheritable(q, k)) for k in INHERITED)):
            raise ValueError(f"{i+1}ページの本文または構成が異なります")


def follow_insertion(states, before, found, layouts, stay):
    """Map every page of the copy that kept its pages into the copy that gained some.

    Raise unless each page with unshared ink has exactly one possible position.
    """
    other = 1 - stay
    old, new = layouts[stay][1:], layouts[other][1:]
    # Blank pages look alike, so the ink they already had tells them apart.
    seen = defaultdict(set)
    for (i, _), (j, _) in same_strokes(before[stay], found[other]):
        if old[i] == new[j]:
            seen[i].add(j)
    claimed = set().union(*seen.values())
    places = defaultdict(list)
    for j, page in enumerate(new):
        places[page].append(j)
    options = [sorted(seen[i]) if i in seen else [j for j in places[page] if j not in claimed]
               for i, page in enumerate(old)]
    # Pages keep their order. These are the first and the last position each can take.
    first, last = [], []
    for page in options:
        first.append(next((j for j in page if not first or j > first[-1]), None))
        if first[-1] is None:
            raise ValueError("ページの追加以外の変更があります")
    for page in reversed(options):
        last.append(next(j for j in reversed(page) if not last or j < last[-1]))
    last.reverse()

    touched = {key[0] for key, (sid, _) in states[stay].live.items() if sid not in states[other].known}
    if any(first[i] != last[i] for i in touched):
        raise ValueError("手書きのあるページの移動先を一つに決められません")
    copies = Counter((key[1], stroke) for key, stroke in found[other].items())
    if any(sid in states[stay].dead and copies[key[1], found[other][key]] > 1
           for key, (sid, _) in states[other].live.items()):
        raise ValueError("手書きを消したページの移動先を一つに決められません")
    return first


def renumber(state, book, found, pages):
    live = {(pages[n], nm): (sid, stroke_hash(pages[n], found[n, nm]))
            for (n, nm), (sid, _) in state.live.items()}
    book.inks = {(pages[n], nm): ink for (n, nm), ink in book.inks.items()}
    # The other copy already holds the same annotations.
    book.others = []
    return State(state.document, live, state.dead)


def combine(states, books):
    dead = states[0].dead | states[1].dead
    sources = {}
    for side, state in enumerate(states):
        for key, (sid, h) in state.live.items():
            if sid in dead:
                continue
            if sid in sources:
                old, _, previous = sources[sid]
                if previous != h:
                    raise ValueError("同じ同期IDに異なる線があります")
                if old <= key:
                    continue
            sources[sid] = key, side, h

    # Two editors may independently reuse the same page-local PDF name.
    live = {}
    reserved = {(n, text(a, "NM")) for book in books
                for n, others in enumerate(book.others) for a in others}
    for sid, (key, side, h) in sorted(sources.items()):
        if key in live:
            key = key[0], sid
        if key in live or key in reserved:
            raise ValueError("注釈の識別情報が重複しています")
        live[key] = sid, h
    return State(states[0].document, live, dead), sources


def render(book, current, target, sources, books):
    for key, row in current.live.items():
        if target.live.get(key) != row:
            book.remove(key)
    grafts = [pdf.pdf_new_graft_map(book.raw) for _ in books]
    for key, (sid, h) in target.live.items():
        if current.live.get(key) == (sid, h):
            continue
        original, side, _ = sources[sid]
        ink = books[side].inks[original]
        if "Popup" in entries(ink):
            raise ValueError("ポップアップ付きの線の転送は保留します")
        obj = book.add(key, ink, grafts[side])
        if key != original:
            book.doc.xref_set_key(pdf.pdf_to_num(obj), "NM", pymupdf.get_pdf_str(key[1]))
    return target.save(book)


def file_identity(path):
    # Read only the catalog when looking through unrelated, potentially large PDFs.
    with pymupdf.open(path) as doc:
        if not doc.is_pdf or doc.needs_pass or doc.xref_get_key(doc.pdf_catalog(), FIELD)[0] == "null":
            return None
        return State.from_pdf(doc).document


def describe(data):
    """Return the document ID, page layout and layout marks to record after a sync."""
    book = Book(data, "同期対象")
    state = State.read(book)
    return state.document, book.layout(), sorted(state.marks)


def identity(data):
    book = Book(data, "同期対象")
    if book.doc.xref_get_key(book.doc.pdf_catalog(), FIELD)[0] == "null":
        return None
    return State.read(book).document


def checkpoint(data):
    book = Book(data, "同期対象")
    if book.doc.xref_get_key(book.doc.pdf_catalog(), FIELD)[0] == "null":
        return initialize(data)
    state = State.read(book)
    current = prepare(strokes(book), state)
    return data if current == state else current.save(book)


def newest(before, clean):
    """Return the side that supersedes a copy nobody has edited, if there is one."""
    for side in (0, 1):
        if (clean[1 - side] and before[side].follows(before[1 - side])
                and not (clean[side] and before[0] == before[1])):
            return side
    return None


def replacement(books, before, side, raw):
    """Return the newer copy with its sync state, and whether the older one had more in it."""
    found = strokes(books[side])
    old, new = books[1 - side].layout(), books[side].layout()
    state = update(found, before[side], new, old)
    return raw if state == before[side] else state.save(books[side]), Counter(old) - Counter(new)


def merge(books, before, data, synced):
    """Return both copies with their own state, then both with the combined ink."""
    found = [strokes(book) for book in books]
    if synced and synced.layout:
        layouts = [book.layout() for book in books]
        fits = [old.fits(f, layout, synced.layout) for old, f, layout in zip(before, found, layouts)]
        states = [update(f, old, layout, synced.layout) for f, old, layout in zip(found, before, layouts)]
        kept = [fit and layout == synced.layout and old.marks == synced.marks
                for fit, layout, old in zip(fits, layouts, before)]
    else:
        states = [prepare(f, old) for f, old in zip(found, before)]
        kept = None
    stay = None
    try:
        compatible(*books)
    except ValueError as error:
        if not synced:
            raise
        if any(not state.marks >= synced.marks for state in before):
            raise ValueError(f"前回の同期より古いページ構成です  {error}") from error
        if not kept or kept[0] == kept[1]:
            raise ValueError(f"PC と端末の変更が競合しています  {error}") from error
        stay = kept.index(True)
        try:
            pages = follow_insertion(states, before, found, layouts, stay)
            compatible(books[stay], books[1 - stay], pages)
        except ValueError as reason:
            raise ValueError(f"PC と端末の変更が競合しています  {reason}") from error
    else:
        for side in (0, 1) if kept else ():
            other = 1 - side
            recorded = before[side] if fits[side] else states[side]
            if shifted(recorded, found[other]) and not states[other].follows(states[side]):
                raise ValueError("PC と端末の変更が競合しています  同じ見た目のページが入れ替わっています")
    prepared = [s.save(b) if s != old else raw
                for s, b, old, raw in zip(states, books, before, data)]
    if stay is not None:
        states[stay] = renumber(states[stay], books[stay], found[stay], pages)
    target, sources = combine(states, books)
    merged = {side: render(books[side], states[side], target, sources, books)
              if states[side] != target else prepared[side]
              for side in (0, 1) if side != stay}
    if stay is not None:
        merged[stay] = merged[1 - stay]
    return prepared, [merged[0], merged[1]]


def exchange(left, right, write, expected_document=None, synced=None, keep=None):
    """Bring two copies of one document together.

    write(side, expected_bytes, new_bytes) must persist or raise before returning.
    keep(bytes) is called before the left copy is replaced by one that lacks some of its pages.
    Without synced, only ink can be merged.
    """
    data = [left, right]
    books = [Book(raw, "同期対象") for raw in data]
    before = [State.read(book) for book in books]
    if (before[0].document != before[1].document
            or expected_document is not None and before[0].document != expected_document):
        raise ValueError("別の文書です")
    side = newest(before, synced.clean) if synced else None
    if side is None:
        phases = merge(books, before, data, synced)
    else:
        raw, lost = replacement(books, before, side, data[side])
        if lost and side == 1 and keep:
            keep(data[0])
        phases = [raw if i == side else old for i, old in enumerate(data)], [raw, raw]
    # Both replicas must acknowledge their own changes before either imports the other's.
    for phase in phases:
        for side, raw in enumerate(phase):
            if raw != data[side]:
                write(side, data[side], raw)
                data[side] = raw
