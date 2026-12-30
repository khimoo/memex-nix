"""Two-phase ink exchange. Callers must serialize edits and writes."""

from dataclasses import dataclass
from hashlib import sha256
import json
from uuid import UUID, uuid4, uuid5

import pymupdf
from pymupdf import mupdf as pdf

from inkmerge import Book, Comparison, INHERITED, entries, text

FIELD = "QuadernoInkState"


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)


def digest(value):
    return sha256(encode(value).encode()).hexdigest()


def inspect(book):
    if not book.pages:
        raise ValueError("ページのない PDF です")
    if book.doc.get_sigflags() > 0:
        raise ValueError("署名のあるPDFは対象外です")
    hashes = {}
    for number, page in enumerate(book.doc):
        for ink in page.annots(types=[pymupdf.PDF_ANNOT_INK]):
            key = number, ink.info["id"]
            if key not in book.inks or not ink.vertices:
                raise ValueError("識別情報または座標のない線があります")
            if entries(book.inks[key]).keys() & {"IRT", "OC", "StructParent"}:
                raise ValueError("関連オブジェクトのある線は対象外です")
            hashes[key] = digest([number, ink.vertices, ink.colors, ink.border,
                                  ink.opacity, ink.info["content"]])
    if hashes.keys() != book.inks.keys():
        raise ValueError("読み取れない線があります")
    return hashes


@dataclass
class State:
    document: str
    live: dict
    dead: set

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


def prepare(book, before):
    live = {}
    dead = before.dead.copy()
    # A PDF copied before the next sync can carry the same unrecorded stroke
    # to two PCs. Include the prior state so a later redraw has a fresh ID.
    version = digest(before.payload())
    for key, h in inspect(book).items():
        old = before.live.get(key)
        if old and old[1] == h:
            live[key] = old
        else:
            sid = uuid5(UUID(before.document), encode([version, key, h])).hex
            live[key] = sid, h
    dead.update(sid for k, (sid, h) in before.live.items() if live.get(k) != (sid, h))
    return State(before.document, live, dead)


def compatible(a, b):
    if len(a.pages) != len(b.pages):
        raise ValueError("ページ数が異なります")
    match = Comparison(a.pages, b.pages)
    for i, (p, q) in enumerate(zip(a.pages, b.pages)):
        if (len(a.others[i]) != len(b.others[i])
                or not all(map(match.same, a.others[i], b.others[i]))):
            raise ValueError(f"{i+1}ページの手書き以外の注釈が異なります")
        if not (match.fields(p, q, ("Parent", "Annots", *INHERITED))
                and all(match.same(pdf.pdf_dict_gets_inheritable(p, k),
                                   pdf.pdf_dict_gets_inheritable(q, k)) for k in INHERITED)):
            raise ValueError(f"{i+1}ページの本文または構成が異なります")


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
    current = prepare(book, state)
    return data if current == state else current.save(book)


def exchange(left, right, write, expected_document=None):
    """write(side, expected_bytes, new_bytes) must persist or raise before returning."""
    data = [left, right]
    books = [Book(raw, "同期対象") for raw in data]
    before = [State.read(book) for book in books]
    if (before[0].document != before[1].document
            or expected_document is not None and before[0].document != expected_document):
        raise ValueError("別の文書です")
    compatible(*books)
    states = [prepare(book, old) for book, old in zip(books, before)]
    target, sources = combine(states, books)
    prepared = [s.save(b) if s != old else raw
                for s, b, old, raw in zip(states, books, before, data)]
    merged = [render(b, s, target, sources, books) if s != target else raw
              for b, s, raw in zip(books, states, prepared)]
    # Both replicas must acknowledge their own changes before either imports ink.
    for phase in (prepared, merged):
        for side, raw in enumerate(phase):
            if raw != data[side]:
                write(side, data[side], raw)
                data[side] = raw
