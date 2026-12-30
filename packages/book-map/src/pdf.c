#include <mupdf/fitz.h>
#include <mupdf/pdf.h>
#include <stdlib.h>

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
