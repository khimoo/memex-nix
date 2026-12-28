from math import isclose

import pymupdf
from pymupdf import mupdf as pdf


INHERITED = ("Resources", "MediaBox", "CropBox", "Rotate")
ENCODING = ("Length", "Filter", "DecodeParms", "DL")


def items(array):
    return [pdf.pdf_array_get(array, i) for i in range(pdf.pdf_array_len(array))]


def entries(obj, skip=()):
    pairs = ((pdf.pdf_to_name(pdf.pdf_dict_get_key(obj, i)), pdf.pdf_dict_get_val(obj, i))
             for i in range(pdf.pdf_dict_len(obj)))
    return {k: v for k, v in pairs if k not in skip and not pdf.pdf_is_null(v)}


def text(annot, key):
    return pdf.pdf_to_text_string(pdf.pdf_dict_gets(annot, key))


def ink_id(annot):
    """Return the NM of an ink annotation, or of the ink that owns a popup."""
    subtype = pdf.pdf_to_name(pdf.pdf_dict_gets(annot, "Subtype"))
    if subtype == "Popup":
        annot = pdf.pdf_dict_gets(annot, "Parent")
        subtype = pdf.pdf_to_name(pdf.pdf_dict_gets(annot, "Subtype"))
    return text(annot, "NM") if subtype == "Ink" else ""


class Book:
    def __init__(self, data, name):
        try:
            self.doc = pymupdf.open(stream=data, filetype="pdf")
        except RuntimeError as error:
            raise ValueError(f"{name}のPDFを開けません") from error
        if self.doc.is_repaired or self.doc.needs_pass or self.doc.metadata["encryption"]:
            raise ValueError(f"{name}のPDFが破損しているか、暗号化されています")
        self.raw = pymupdf._as_pdf_document(self.doc)
        self.pages = [pdf.pdf_lookup_page_obj(self.raw, i) for i in range(self.doc.page_count)]
        # NM is unique only within a page, so the page number is part of the key.
        self.inks = {}
        self.others = []
        for number, page in enumerate(self.pages):
            others = []
            for annot in items(pdf.pdf_dict_gets(page, "Annots")):
                nm = ink_id(annot)
                if not nm:
                    others.append(annot)
                elif pdf.pdf_to_name(pdf.pdf_dict_gets(annot, "Subtype")) == "Ink":
                    if (number, nm) in self.inks:
                        raise ValueError(f"{name}の{number + 1}ページで線の識別情報が重複しています")
                    self.inks[number, nm] = annot
            self.others.append(others)

    def root(self, key):
        return pdf.pdf_dict_gets(pdf.pdf_trailer(self.raw), key)

    def remove(self, key):
        number, nm = key
        annots = pdf.pdf_dict_gets(self.pages[number], "Annots")
        for i in reversed(range(pdf.pdf_array_len(annots))):
            if ink_id(pdf.pdf_array_get(annots, i)) == nm:
                pdf.pdf_array_delete(annots, i)

    def add(self, key, ink, grafts):
        # Copying the object keeps the pen's appearance and device data, which
        # recreating the ink from its points would lose.
        page = self.pages[key[0]]
        copy = pdf.pdf_copy_dict(ink)
        for field in ("P", "Popup", "StructParent"):
            pdf.pdf_dict_dels(copy, field)
        annot = pdf.pdf_add_object(self.raw, pdf.pdf_graft_mapped_object(grafts, copy))
        pdf.pdf_dict_puts(annot, "P", page)
        annots = pdf.pdf_dict_gets(page, "Annots")
        if not pdf.pdf_is_array(annots):
            annots = pdf.pdf_new_array(self.raw, 1)
            pdf.pdf_dict_puts(page, "Annots", annots)
        pdf.pdf_array_push(annots, annot)


class Comparison:
    """Compare two object graphs, ignoring object numbers and stream compression."""

    def __init__(self, left=(), right=()):
        self.left = {pdf.pdf_to_num(p) for p in left}
        self.right = {pdf.pdf_to_num(p) for p in right}
        self.seen = {(pdf.pdf_to_num(a), pdf.pdf_to_num(b)) for a, b in zip(left, right)}

    def fields(self, a, b, skip=()):
        x, y = entries(a, skip), entries(b, skip)
        return x.keys() == y.keys() and all(self.same(x[k], y[k]) for k in x)

    def same(self, a, b, tolerance=1e-4):
        # Outlines are long linked lists, so recursion would overflow.
        todo = [(a, b)]
        while todo:
            a, b = todo.pop()
            if pdf.pdf_is_indirect(a) and pdf.pdf_is_indirect(b):
                pair = pdf.pdf_to_num(a), pdf.pdf_to_num(b)
                if pair in self.seen:
                    continue
                if pair[0] in self.left or pair[1] in self.right:
                    return False
                self.seen.add(pair)
            if pdf.pdf_is_array(a) and pdf.pdf_is_array(b):
                x, y = items(a), items(b)
                if len(x) != len(y):
                    return False
                todo.extend(zip(x, y))
            elif pdf.pdf_is_dict(a) and pdf.pdf_is_dict(b):
                stream = pdf.pdf_is_stream(a)
                if stream != pdf.pdf_is_stream(b) or stream and not self.same_data(a, b):
                    return False
                skip = ENCODING if stream else ()
                x, y = entries(a, skip), entries(b, skip)
                if x.keys() != y.keys():
                    return False
                todo.extend((x[k], y[k]) for k in x)
            elif (pdf.pdf_is_real(a) or pdf.pdf_is_real(b)) and pdf.pdf_is_number(a) and pdf.pdf_is_number(b):
                if not isclose(pdf.pdf_to_real(a), pdf.pdf_to_real(b), rel_tol=1e-6, abs_tol=tolerance):
                    return False
            elif pdf.pdf_objcmp_resolve(a, b):
                return False
        return True

    def same_data(self, a, b):
        def data(load, obj):
            return load(obj).fz_buffer_extract()
        if (data(pdf.pdf_load_raw_stream, a) == data(pdf.pdf_load_raw_stream, b)
                and all(self.same(pdf.pdf_dict_gets(a, k), pdf.pdf_dict_gets(b, k))
                        for k in ("Filter", "DecodeParms"))):
            return True
        try:
            return data(pdf.pdf_load_stream, a) == data(pdf.pdf_load_stream, b)
        except pdf.FzErrorBase:
            return False


def equivalent(a, b):
    """Compare what the user drew. The device rounds points and rewrites the rest."""
    def number(value, default):
        return default if pdf.pdf_is_null(value) else pdf.pdf_to_real(value)

    def width(ink):
        border = pdf.pdf_array_get(pdf.pdf_dict_gets(ink, "Border"), 2)
        return number(pdf.pdf_dict_getp(ink, "BS/W"), number(border, 1))

    def opacity(ink):
        return number(pdf.pdf_dict_gets(ink, "CA"), 1)

    def close(key, tolerance):
        return Comparison().same(pdf.pdf_dict_gets(a, key), pdf.pdf_dict_gets(b, key), tolerance)

    return (close("InkList", .1) and close("C", .005)
            and isclose(width(a), width(b), abs_tol=.01)
            and isclose(opacity(a), opacity(b), abs_tol=.005)
            and text(a, "Contents") == text(b, "Contents"))


def check_local(base, local):
    """Reject every local change other than an ink added or deleted."""
    error = "のPCでの変更は統合できません。統合できるのは識別情報のある線の追加と削除だけです"
    if len(base.pages) != len(local.pages):
        raise ValueError("ページ構成" + error)
    match = Comparison(base.pages, local.pages)
    # PDF editors stamp these two on every save.
    if not (match.fields(base.root("Info"), local.root("Info"), ("ModDate", "Producer"))
            and match.fields(base.root("Root"), local.root("Root"), ("Pages",))):
        raise ValueError("文書情報" + error)
    for number, (a, b) in enumerate(zip(base.pages, local.pages)):
        x, y = base.others[number], local.others[number]
        if not (match.fields(a, b, ("Parent", "Annots", *INHERITED))
                and all(match.same(pdf.pdf_dict_gets_inheritable(a, k),
                                   pdf.pdf_dict_gets_inheritable(b, k)) for k in INHERITED)
                and len(x) == len(y) and all(map(match.same, x, y))):
            raise ValueError(f"{number + 1}ページ" + error)
    for key in base.inks.keys() & local.inks.keys():
        if not match.same(base.inks[key], local.inks[key]):
            raise ValueError(f"{key[0] + 1}ページの既存の線" + error)
    for key in local.inks.keys() - base.inks.keys():
        if entries(local.inks[key]).keys() & {"IRT", "OC"}:
            raise ValueError(f"{key[0] + 1}ページの返信またはレイヤー付きの線" + error)


def merge(base: bytes, local: bytes, remote: bytes) -> bytes:
    """Apply the ink added and deleted between base and local to remote."""
    if local == base:
        return remote
    before, ours = Book(base, "前回"), Book(local, "PC")
    check_local(before, ours)
    added = [key for key in ours.inks if key not in before.inks]
    removed = before.inks.keys() - ours.inks.keys()
    if not added and not removed:
        return remote
    theirs = Book(remote, "端末")
    if (len(before.pages) != len(theirs.pages)
            or not all(Comparison().same(*(pdf.pdf_dict_gets_inheritable(p, "MediaBox") for p in pair))
                       for pair in zip(before.pages, theirs.pages))):
        raise ValueError("端末でページの構成が変わりました")
    match = Comparison(before.pages, theirs.pages)
    for number in {page for page, _ in (*added, *removed)}:
        a, b = before.pages[number], theirs.pages[number]
        if not (match.same(pdf.pdf_dict_gets(a, "Contents"), pdf.pdf_dict_gets(b, "Contents"))
                and all(match.same(pdf.pdf_dict_gets_inheritable(a, field),
                                   pdf.pdf_dict_gets_inheritable(b, field))
                        for field in INHERITED)):
            raise ValueError(f"端末で{number + 1}ページの本文または向きが変わりました")
    dirty = False
    for key in removed & theirs.inks.keys():
        if not equivalent(before.inks[key], theirs.inks[key]):
            raise ValueError(f"{key[0] + 1}ページでPCが削除した線を端末が編集しています")
        theirs.remove(key)
        dirty = True
    grafts = pdf.pdf_new_graft_map(theirs.raw)
    for key in added:
        number, nm = key
        if key in theirs.inks:
            if not equivalent(ours.inks[key], theirs.inks[key]):
                raise ValueError(f"{number + 1}ページの同じ線にPCと端末で異なる変更があります")
            continue
        if any(text(annot, "NM") == nm for annot in theirs.others[number]):
            raise ValueError(f"{number + 1}ページで線と別の注釈の識別情報が重複しています")
        theirs.add(key, ours.inks[key], grafts)
        dirty = True
    return theirs.doc.tobytes() if dirty else remote
