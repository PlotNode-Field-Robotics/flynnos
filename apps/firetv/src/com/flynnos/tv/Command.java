package com.flynnos.tv;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/** One thing to show, handed from the listener to the screen. */
final class Command {
    final String kind;
    final byte[] body;
    final int page;
    final long started = System.nanoTime();
    private final CountDownLatch done = new CountDownLatch(1);
    private volatile String error;
    private volatile long drawnMs = -1;
    private volatile int pages = -1;

    Command(String kind, byte[] body, int page) {
        this.kind = kind;
        this.body = body;
        this.page = page;
    }

    void drawn(int pageCount) {
        drawnMs = (System.nanoTime() - started) / 1_000_000;
        pages = pageCount;
        done.countDown();
    }

    void failed(String why) {
        error = why;
        done.countDown();
    }

    boolean await(long seconds) throws InterruptedException {
        return done.await(seconds, TimeUnit.SECONDS);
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
