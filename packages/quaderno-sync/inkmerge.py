from collections import deque
from hashlib import sha256
import json
from math import isclose

import pymupdf
from pymupdf import mupdf as pdf


INHERITED = ("Resources", "MediaBox", "CropBox", "Rotate")
ENCODING = ("Length", "Filter", "DecodeParms", "DL")
IMAGE_FILTERS = {"DCTDecode", "JPXDecode", "JBIG2Decode", "CCITTFaxDecode"}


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

    def layout(self):
        """Fingerprint the outline, then every page without its ink.

        Unlike Comparison, this can be stored and compared with a later file.
        Equal fingerprints mean equal content; a rewritten file may differ.
        """
        outline = [[level, title] for level, title, _ in self.doc.get_toc()]
        numbers = {pdf.pdf_to_num(page) for page in self.pages}
        streams = {}
        return [sha256(json.dumps(outline).encode()).hexdigest()[:32],
                *(self.fingerprint(i, numbers, streams) for i in range(len(self.pages)))]

    def fingerprint(self, number, numbers, streams):
        page = self.pages[number]
        out = sha256()
        seen = {}
        todo = deque()

        def put(obj):
            if pdf.pdf_is_indirect(obj) and (pdf.pdf_is_dict(obj) or pdf.pdf_is_array(obj)):
                num = pdf.pdf_to_num(obj)
                if num in numbers:
                    # Page numbers shift when pages are inserted.
                    out.update(b"self " if num == pdf.pdf_to_num(page) else b"page ")
                    return
                if num not in seen:
                    seen[num] = len(seen)
                    todo.append(obj)
                out.update(b"ref%d " % seen[num])
            else:
                expand(obj)

        def expand(obj):
            if pdf.pdf_is_array(obj):
                out.update(b"[")
                for item in items(obj):
                    put(item)
                out.update(b"]")
            elif pdf.pdf_is_dict(obj):
                skip = ()
                if pdf.pdf_is_stream(obj):
                    skip, data = self.stream(obj, streams)
                    out.update(data)
                fields(entries(obj, skip))
            elif pdf.pdf_is_number(obj):
                out.update(b"%.3f " % (round(pdf.pdf_to_real(obj), 3) + 0.0))
            elif pdf.pdf_is_name(obj):
                out.update(f"/{pdf.pdf_to_name(obj)} ".encode())
            else:
                buffer = pdf.FzBuffer(64)
                printer = pdf.FzOutput(buffer)
                pdf.pdf_print_obj(printer, obj, 1, 1)
                printer.fz_close_output()
                out.update(buffer.fz_buffer_extract() + b" ")

        def fields(values):
            out.update(b"<<")
            for key in sorted(values):
                out.update(f"/{key} ".encode())
                put(values[key])
            out.update(b">>")

        body = entries(page, ("Parent", "Annots", *INHERITED))
        inherited = {k: pdf.pdf_dict_gets_inheritable(page, k) for k in INHERITED}
        fields(body | {k: v for k, v in inherited.items() if not pdf.pdf_is_null(v)})
        for annot in self.others[number]:
            put(annot)
        while todo:
            expand(todo.popleft())
        return out.hexdigest()[:32]

    @staticmethod
    def stream(obj, cache):
        num = pdf.pdf_to_num(obj)
        if num not in cache:
            filters = pdf.pdf_dict_gets(obj, "Filter")
            names = items(filters) if pdf.pdf_is_array(filters) else [filters]
            # Decoding scanned pages is slow, and editors do not recompress them.
            image = any(pdf.pdf_to_name(name) in IMAGE_FILTERS for name in names)
            skip, load = (("Length", "DL"), pdf.pdf_load_raw_stream) if image else (ENCODING, pdf.pdf_load_stream)
            cache[num] = skip, sha256(load(obj).fz_buffer_extract()).digest()
        return cache[num]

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
        return annot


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
