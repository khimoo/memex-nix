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
