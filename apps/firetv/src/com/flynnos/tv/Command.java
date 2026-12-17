package com.flynnos.tv;

import android.graphics.Bitmap;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** One thing to show, handed from the listener to the screen, ready to draw. */
final class Command {
    final String kind;
    final Bitmap bitmap;
    final String text;
    final int pages;
    /** Web pages: layout width in CSS pixels (0: the page's own), and whether to hide the site's own menus. */
    final int width;
    final boolean bare;
    /** Web pages: scale the page down to fit the screen's height. */
    final boolean fit;
    private volatile int cssWidth = -1;
    final long started = System.nanoTime();
    private final CountDownLatch done = new CountDownLatch(1);
    private volatile String error;
    private volatile long drawnMs = -1;

    private Command(String kind, Bitmap bitmap, String text, int pages, int width, boolean bare, boolean fit) {
        this.kind = kind;
        this.bitmap = bitmap;
        this.text = text;
        this.pages = pages;
        this.width = width;
        this.bare = bare;
        this.fit = fit;
    }

    private Command(String kind, Bitmap bitmap, String text, int pages) {
        this(kind, bitmap, text, pages, 0, false, false);
    }

    static Command picture(Bitmap b) {
        return new Command("picture", b, null, -1);
    }

    static Command pdf(Bitmap b, int pages) {
        return new Command("pdf", b, null, pages);
    }

    static Command text(String t) {
        return new Command("text", null, t, -1);
    }

    static Command web(String url, int width, boolean bare, boolean fit) {
        return new Command("web", null, url, -1, width, bare, fit);
    }

    /** The page's width in CSS pixels once it loaded; -1 if not known. */
    void cssWidth(int w) {
        cssWidth = w;
    }

    int cssWidth() {
        return cssWidth;
    }

    void drawn() {
        drawnMs = (System.nanoTime() - started) / 1_000_000;
        done.countDown();
    }

    void failed(String why) {
        error = why;
        done.countDown();
    }

    boolean await(long millis) throws InterruptedException {
        return done.await(millis, TimeUnit.MILLISECONDS);
    }

    String error() {
        return error;
    }

    long drawnMs() {
        return drawnMs;
    }

    int pages() {
        return pages;
    }
}
