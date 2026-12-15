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
    final long started = System.nanoTime();
    private final CountDownLatch done = new CountDownLatch(1);
    private volatile String error;
    private volatile long drawnMs = -1;

    private Command(String kind, Bitmap bitmap, String text, int pages) {
        this.kind = kind;
        this.bitmap = bitmap;
        this.text = text;
        this.pages = pages;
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

    static Command web(String url) {
        return new Command("web", null, url, -1);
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
