package com.flynnos.tv;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.pdf.PdfRenderer;
import android.os.ParcelFileDescriptor;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;

/**
 * Draws PDF pages on the request's thread with Android's PdfRenderer. Fire OS
 * ships no working PDF engine (its libpdfium is a stub), so there every PDF
 * has 0 pages and the sender draws pages itself; see the README.
 */
final class Pdfs {
    private static PdfRenderer renderer;
    private static ParcelFileDescriptor fd;
    private static File file;

    private Pdfs() {
    }

    static final class Page {
        final Bitmap bitmap;
        final int pages;
        final String error;

        Page(Bitmap bitmap, int pages, String error) {
            this.bitmap = bitmap;
            this.pages = pages;
            this.error = error;
        }
    }

    /** Page {@code number} (from 1) of the PDF in {@code data}; empty data: of the PDF already open. */
    static synchronized Page render(Context ctx, byte[] data, int number, int[] screen) throws IOException {
        if (data.length > 0) {
            close();
            file = new File(ctx.getCacheDir(), "shown.pdf");
            try (FileOutputStream o = new FileOutputStream(file)) {
                o.write(data);
            }
            fd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY);
            try {
                renderer = new PdfRenderer(fd);
            } catch (IOException | SecurityException e) {
                // not a PDF or a broken one (IOException), or locked with a password
                close();
                return new Page(null, -1, "this screen cannot open that PDF: broken, or locked with a password");
            }
        } else if (renderer == null) {
            return new Page(null, -1, "no PDF is open: send one");
        }
        int count = renderer.getPageCount();
        if (number < 1 || number > count) {
            return new Page(null, count, "no page " + number + ": the PDF has " + count);
        }
        PdfRenderer.Page p = renderer.openPage(number - 1);
        try {
            float scale = Math.min((float) screen[0] / p.getWidth(), (float) screen[1] / p.getHeight());
            int w = Math.max(1, Math.round(p.getWidth() * scale));
            int h = Math.max(1, Math.round(p.getHeight() * scale));
            Bitmap b = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
            b.eraseColor(Color.WHITE);
            p.render(b, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
            return new Page(b, count, null);
        } finally {
            p.close();
        }
    }

    static synchronized void close() {
        try {
            if (renderer != null) renderer.close();
            if (fd != null) fd.close();
        } catch (IOException ignored) {
        }
        if (file != null && !file.delete()) file.deleteOnExit();
        renderer = null;
        fd = null;
        file = null;
    }
}
