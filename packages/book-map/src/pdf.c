#include <mupdf/fitz.h>
#include <mupdf/pdf.h>
#include <stdlib.h>
#include <string.h>

// Keep MuPDF's longjmp exception boundary entirely within C.
typedef struct {
    fz_context *ctx;
    fz_document *doc;
    fz_display_list *list, *overlay;
    fz_rect bounds;
} Book;

void book_close(Book *b) {
    fz_drop_display_list(b->ctx, b->list);
    fz_drop_display_list(b->ctx, b->overlay);
    fz_drop_document(b->ctx, b->doc);
    fz_drop_context(b->ctx);
    free(b);
}

Book *book_open(const char *path, int *count) {
    Book *b = calloc(1, sizeof(Book));
    fz_var(b);
    if (!b)
        return NULL;
    fz_context *ctx = b->ctx = fz_new_context(NULL, NULL, 64 << 20);
    if (!ctx) {
        free(b);
        return NULL;
    }
    fz_try(ctx) {
        fz_register_document_handlers(ctx);
        b->doc = fz_open_document(ctx, path);
        *count = fz_count_pages(ctx, b->doc);
        if (*count <= 0)
            fz_throw(ctx, FZ_ERROR_FORMAT, "Empty document");
    }
    fz_catch(ctx) {
        book_close(b);
        return NULL;
    }
    return b;
}

typedef int (*visit_fn)(void *, const char *, int, float, float, float, float);
typedef void (*point_fn)(void *, int, float, float);

int book_load(Book *b, int index, float *bounds, void *state, visit_fn visit, point_fn point) {
    fz_context *ctx = b->ctx;
    fz_page *page = NULL;
    fz_device *dev = NULL;
    fz_var(page);
    fz_var(dev);
    fz_try(ctx) {
        fz_drop_display_list(ctx, b->list);
        fz_drop_display_list(ctx, b->overlay);
        b->list = b->overlay = NULL;
        page = fz_load_page(ctx, b->doc, index);
        b->bounds = fz_bound_page(ctx, page);
        bounds[0] = b->bounds.x0;
        bounds[1] = b->bounds.y0;
        bounds[2] = b->bounds.x1;
        bounds[3] = b->bounds.y1;
        b->list = fz_new_display_list_from_page_contents(ctx, page);
        b->overlay = fz_new_display_list(ctx, b->bounds);
        dev = fz_new_list_device(ctx, b->overlay);
        pdf_page *pdf = pdf_page_from_fz_page(ctx, page);
        if (pdf) {
            fz_rect r = b->bounds;
            float s = fz_min(612 / (r.x1 - r.x0), 792 / (r.y1 - r.y0));
            fz_matrix m = fz_make_matrix(s, 0, 0, s, (612 - s * (r.x1 + r.x0)) / 2,
                                         (792 - s * (r.y1 + r.y0)) / 2);
            for (pdf_annot *a = pdf_first_annot(ctx, pdf); a; a = pdf_next_annot(ctx, a)) {
                int type = pdf_annot_type(ctx, a);
                if (type == PDF_ANNOT_INK || type == PDF_ANNOT_HIGHLIGHT) {
                    const char *nm = pdf_to_text_string(
                        ctx, pdf_dict_gets(ctx, pdf_annot_obj(ctx, a), "NM"));
                    fz_rect rect = fz_transform_rect(pdf_bound_annot(ctx, a), m);
                    int show = visit(state, nm, type == PDF_ANNOT_INK, rect.x0, rect.y0,
                                     rect.x1, rect.y1);
                    if (!show)
                        continue;
                    if (type == PDF_ANNOT_INK) {
                        int n = pdf_annot_ink_list_count(ctx, a);
                        for (int i = 0; i < n; i++) {
                            int count = pdf_annot_ink_list_stroke_count(ctx, a, i);
                            for (int j = 0; j < count; j++) {
                                fz_point p = fz_transform_point(
                                    pdf_annot_ink_list_stroke_vertex(ctx, a, i, j), m);
                                point(state, j == 0, p.x, p.y);
                            }
                        }
                    }
                }
                pdf_run_annot(ctx, a, dev, fz_identity, NULL);
            }
        } else {
            fz_run_page_annots(ctx, page, dev, fz_identity, NULL);
        }
        fz_run_page_widgets(ctx, page, dev, fz_identity, NULL);
        fz_close_device(ctx, dev);
    }
    fz_always(ctx) {
        fz_drop_device(ctx, dev);
        fz_drop_page(ctx, page);
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

int book_render(Book *b, int x, int y, int w, int h, float scale, unsigned char *pixels) {
    fz_context *ctx = b->ctx;
    fz_pixmap *pix = NULL;
    fz_device *dev = NULL;
    fz_var(pix);
    fz_var(dev);
    fz_try(ctx) {
        fz_rect r = b->bounds;
        float s = scale * fz_min(612 / (r.x1 - r.x0), 792 / (r.y1 - r.y0));
        float tx = (612 * scale - s * (r.x1 + r.x0)) / 2 - x;
        float ty = (792 * scale - s * (r.y1 + r.y0)) / 2 - y;
        pix = fz_new_pixmap_with_data(ctx, fz_device_rgb(ctx), w, h, NULL, 0, 3 * w, pixels);
        fz_clear_pixmap_with_value(ctx, pix, 255);
        dev = fz_new_draw_device(ctx, fz_identity, pix);
        fz_run_display_list(ctx, b->list, dev, fz_make_matrix(s, 0, 0, s, tx, ty),
                            fz_make_rect(0, 0, w, h), NULL);
        fz_run_display_list(ctx, b->overlay, dev, fz_make_matrix(s, 0, 0, s, tx, ty),
                            fz_make_rect(0, 0, w, h), NULL);
        fz_close_device(ctx, dev);
    }
    fz_always(ctx) {
        fz_drop_device(ctx, dev);
        fz_drop_pixmap(ctx, pix);
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

// MuPDF's annotation setter accepts rotated page coordinates, before canvas layout.
int book_add_ink(Book *b, int index, const char *nm, const char *custom, const fz_point *points,
                 int count) {
    fz_context *ctx = b->ctx;
    fz_page *page = NULL;
    pdf_annot *a = NULL;
    fz_var(page);
    fz_var(a);
    fz_try(ctx) {
        page = fz_load_page(ctx, b->doc, index);
        pdf_page *p = pdf_page_from_fz_page(ctx, page);
        if (!p)
            fz_throw(ctx, FZ_ERROR_FORMAT, "PDF required");
        a = pdf_create_annot(ctx, p, PDF_ANNOT_INK);
        pdf_set_annot_ink_list(ctx, a, 1, &count, points);
        float color[3] = {1, 0.247059f, 0.247059f};
        pdf_set_annot_color(ctx, a, 3, color);
        pdf_set_annot_border_width(ctx, a, 2);
        pdf_set_annot_flags(ctx, a, PDF_ANNOT_IS_PRINT);
        pdf_obj *obj = pdf_annot_obj(ctx, a);
        pdf_dict_puts_drop(ctx, obj, "NM", pdf_new_text_string(ctx, nm));
        if (custom)
            pdf_dict_puts_drop(ctx, obj, "SonyCustom", pdf_new_text_string(ctx, custom));
        pdf_update_annot(ctx, a);
    }
    fz_always(ctx) {
        pdf_drop_annot(ctx, a);
        fz_drop_page(ctx, page);
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

int book_save(Book *b, const char *path) {
    fz_context *ctx = b->ctx;
    fz_try(ctx) {
        pdf_document *pdf = pdf_specifics(ctx, b->doc);
        if (!pdf || pdf_needs_password(ctx, pdf) || pdf->crypt)
            fz_throw(ctx, FZ_ERROR_FORMAT, "Unencrypted PDF required");
        pdf_save_document(ctx, pdf, path, &pdf_default_write_options);
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

// What a page looks like, as a hash that does not depend on how the file stores it. Two saves of
// the same page agree, also when the objects, the compression or the font subsets changed.
typedef struct {
    fz_device super;
    fz_sha256 sha;
    fz_point origin;
    int marks;
    unsigned char style[32];
} Fingerprint;

typedef struct {
    Fingerprint *f;
    fz_matrix ctm;
} Outline;

static void put(Fingerprint *f, const void *data, size_t n) { fz_sha256_update(&f->sha, data, n); }

static void put_int(Fingerprint *f, int n) {
    unsigned char b[4] = {n, n >> 8, n >> 16, n >> 24};
    put(f, b, 4);
}

static void put_length(Fingerprint *f, float v) {
    put_int(f, (int)floorf(fz_clamp(v, -1e6f, 1e6f) * 20 + 0.5f));
}

// Some tools write every number again, a little different. A page has thousands of positions, so
// they need coarse steps, with limits that are not at common values such as 0 or 0.5.
static void put_position(Fingerprint *f, float v) {
    put_int(f, (int)floorf(fz_clamp(v, -1e6f, 1e6f) + 0.37f));
}

static void put_point(Fingerprint *f, fz_point p) {
    put_position(f, p.x - f->origin.x);
    put_position(f, p.y - f->origin.y);
}

static void put_matrix(Fingerprint *f, fz_matrix m) {
    put_length(f, m.a);
    put_length(f, m.b);
    put_length(f, m.c);
    put_length(f, m.d);
    put_point(f, fz_make_point(m.e, m.f));
}

static void put_color(fz_context *ctx, Fingerprint *f, fz_colorspace *cs, const float *color,
                      float alpha) {
    int n = cs ? fz_colorspace_n(ctx, cs) : 0;
    put_int(f, n);
    for (int i = 0; i < n; i++)
        put_int(f, (int)(color[i] * 255 + 0.5f));
    put_int(f, (int)(alpha * 255 + 0.5f));
}

static void outline_point(Outline *o, char op, float x, float y) {
    put(o->f, &op, 1);
    put_point(o->f, fz_transform_point_xy(x, y, o->ctm));
}

static void outline_move(fz_context *ctx, void *o, float x, float y) {
    outline_point(o, 'm', x, y);
}

static void outline_line(fz_context *ctx, void *o, float x, float y) {
    outline_point(o, 'l', x, y);
}

static void outline_curve(fz_context *ctx, void *o, float a, float b, float c, float d, float e,
                          float f) {
    outline_point(o, 'c', a, b);
    outline_point(o, 'c', c, d);
    outline_point(o, 'c', e, f);
}

static void outline_close(fz_context *ctx, void *o) { put(((Outline *)o)->f, "h", 1); }

static void put_path(fz_context *ctx, Fingerprint *f, const fz_path *path, fz_matrix ctm) {
    static const fz_path_walker walker = {.moveto = outline_move,
                                          .lineto = outline_line,
                                          .curveto = outline_curve,
                                          .closepath = outline_close};
    Outline o = {f, ctm};
    fz_walk_path(ctx, path, &walker, &o);
}

static void put_stroke(Fingerprint *f, const fz_stroke_state *s, fz_matrix ctm) {
    put_length(f, s->linewidth * fz_matrix_expansion(ctm));
    for (int i = 0; i < s->dash_len; i++)
        put_length(f, s->dash_list[i]);
}

// The same text can come in one piece or in many, so its style counts only where it changes.
static void put_text(fz_context *ctx, Fingerprint *f, const fz_text *text,
                     const fz_stroke_state *stroke, fz_matrix ctm, fz_colorspace *cs,
                     const float *color, float alpha) {
    for (fz_text_span *span = text->head; span; span = span->next) {
        Fingerprint style = {0};
        unsigned char hash[32];
        fz_matrix m = span->trm;
        m.e = m.f = 0;
        fz_sha256_init(&style.sha);
        put_matrix(&style, fz_concat(m, fz_make_matrix(ctm.a, ctm.b, ctm.c, ctm.d, 0, 0)));
        put_color(ctx, &style, cs, color, alpha);
        if (stroke)
            put_stroke(&style, stroke, ctm);
        fz_sha256_final(&style.sha, hash);
        if (memcmp(hash, f->style, sizeof hash)) {
            memcpy(f->style, hash, sizeof hash);
            put(f, hash, sizeof hash);
        }
        for (int i = 0; i < span->len; i++) {
            fz_text_item *item = &span->items[i];
            // Glyph numbers change with the font subset, so they count only without a character.
            int unknown = item->ucs == 0 || item->ucs == 0xFFFD;
            put_int(f, unknown ? -2 - item->gid : item->ucs);
            put_point(f, fz_transform_point_xy(item->x, item->y, ctm));
        }
    }
}

static void put_image(fz_context *ctx, Fingerprint *f, fz_image *image) {
    for (; image; image = image->mask) {
        put_int(f, image->w);
        put_int(f, image->h);
        fz_compressed_buffer *data = fz_compressed_image_buffer(ctx, image);
        if (data) {
            unsigned char *bytes;
            size_t n = fz_buffer_storage(ctx, data->buffer, &bytes);
            put(f, bytes, n);
        }
    }
}

static void print_fill_path(fz_context *ctx, fz_device *dev, const fz_path *path, int even_odd,
                            fz_matrix ctm, fz_colorspace *cs, const float *color, float alpha,
                            fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put(f, even_odd ? "F" : "f", 1);
    put_color(ctx, f, cs, color, alpha);
    put_path(ctx, f, path, ctm);
}

static void print_stroke_path(fz_context *ctx, fz_device *dev, const fz_path *path,
                              const fz_stroke_state *stroke, fz_matrix ctm, fz_colorspace *cs,
                              const float *color, float alpha, fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put(f, "S", 1);
    put_stroke(f, stroke, ctm);
    put_color(ctx, f, cs, color, alpha);
    put_path(ctx, f, path, ctm);
}

static void print_fill_text(fz_context *ctx, fz_device *dev, const fz_text *text, fz_matrix ctm,
                            fz_colorspace *cs, const float *color, float alpha,
                            fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put_text(ctx, f, text, NULL, ctm, cs, color, alpha);
}

static void print_stroke_text(fz_context *ctx, fz_device *dev, const fz_text *text,
                              const fz_stroke_state *stroke, fz_matrix ctm, fz_colorspace *cs,
                              const float *color, float alpha, fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put_text(ctx, f, text, stroke, ctm, cs, color, alpha);
}

static void print_fill_shade(fz_context *ctx, fz_device *dev, fz_shade *shade, fz_matrix ctm,
                             float alpha, fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put(f, "G", 1);
    put_matrix(f, ctm);
}

static void print_fill_image(fz_context *ctx, fz_device *dev, fz_image *image, fz_matrix ctm,
                             float alpha, fz_color_params params) {
    Fingerprint *f = (Fingerprint *)dev;
    f->marks++;
    put(f, "I", 1);
    put_matrix(f, ctm);
    put_image(ctx, f, image);
}

static void print_fill_image_mask(fz_context *ctx, fz_device *dev, fz_image *image, fz_matrix ctm,
                                  fz_colorspace *cs, const float *color, float alpha,
                                  fz_color_params params) {
    put_color(ctx, (Fingerprint *)dev, cs, color, alpha);
    print_fill_image(ctx, dev, image, ctm, alpha, params);
}

static void print_clip_path(fz_context *ctx, fz_device *dev, const fz_path *path, int even_odd,
                            fz_matrix ctm, fz_rect scissor) {
    put((Fingerprint *)dev, "C", 1);
    put_path(ctx, (Fingerprint *)dev, path, ctm);
}

static void print_clip_image_mask(fz_context *ctx, fz_device *dev, fz_image *image, fz_matrix ctm,
                                  fz_rect scissor) {
    put((Fingerprint *)dev, "M", 1);
    put_matrix((Fingerprint *)dev, ctm);
    put_image(ctx, (Fingerprint *)dev, image);
}

// Annotations do not count, so handwriting and highlights leave the page the same.
int book_fingerprint(Book *b, int index, unsigned char *hash, int *blank) {
    fz_context *ctx = b->ctx;
    fz_page *page = NULL;
    Fingerprint *f = NULL;
    fz_var(page);
    fz_var(f);
    fz_try(ctx) {
        page = fz_load_page(ctx, b->doc, index);
        fz_rect r = fz_bound_page(ctx, page);
        f = fz_new_derived_device(ctx, Fingerprint);
        f->super.fill_path = print_fill_path;
        f->super.stroke_path = print_stroke_path;
        f->super.fill_text = print_fill_text;
        f->super.stroke_text = print_stroke_text;
        f->super.fill_shade = print_fill_shade;
        f->super.fill_image = print_fill_image;
        f->super.fill_image_mask = print_fill_image_mask;
        f->super.clip_path = print_clip_path;
        f->super.clip_image_mask = print_clip_image_mask;
        f->origin = fz_make_point(r.x0, r.y0);
        fz_sha256_init(&f->sha);
        put_length(f, r.x1 - r.x0);
        put_length(f, r.y1 - r.y0);
        fz_run_page_contents(ctx, page, &f->super, fz_identity, NULL);
        fz_close_device(ctx, &f->super);
        *blank = f->marks == 0;
        fz_sha256_final(&f->sha, hash);
    }
    fz_always(ctx) {
        fz_drop_device(ctx, &f->super);
        fz_drop_page(ctx, page);
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

typedef void (*text_fn)(void *, const char *);

// Reports the handwriting that the PDF itself has on a page.
int book_inks(Book *b, int index, void *state, text_fn found) {
    fz_context *ctx = b->ctx;
    fz_try(ctx) {
        pdf_document *pdf = pdf_specifics(ctx, b->doc);
        pdf_obj *page = pdf ? pdf_lookup_page_obj(ctx, pdf, index) : NULL;
        pdf_obj *annots = pdf_dict_gets(ctx, page, "Annots");
        for (int i = 0; i < pdf_array_len(ctx, annots); i++) {
            pdf_obj *a = pdf_array_get(ctx, annots, i);
            const char *nm = pdf_dict_get_text_string(ctx, a, PDF_NAME(NM));
            if (*nm && pdf_name_eq(ctx, pdf_dict_get(ctx, a, PDF_NAME(Subtype)), PDF_NAME(Ink))) {
                fz_rect r = pdf_dict_get_rect(ctx, a, PDF_NAME(Rect));
                char *line = fz_asprintf(ctx, "%s %.1f %.1f", nm, r.x0, r.y0);
                found(state, line);
                fz_free(ctx, line);
            }
        }
    }
    fz_catch(ctx) { return 0; }
    return 1;
}

// Reports the state that quaderno-sync keeps in the PDF, if there is one.
int book_sync_state(Book *b, void *state, text_fn found) {
    fz_context *ctx = b->ctx;
    fz_try(ctx) {
        pdf_document *pdf = pdf_specifics(ctx, b->doc);
        pdf_obj *root = pdf ? pdf_dict_get(ctx, pdf_trailer(ctx, pdf), PDF_NAME(Root)) : NULL;
        pdf_obj *text = pdf_dict_gets(ctx, root, "QuadernoInkState");
        if (text)
            found(state, pdf_to_text_string(ctx, text));
    }
    fz_catch(ctx) { return 0; }
    return 1;
}
