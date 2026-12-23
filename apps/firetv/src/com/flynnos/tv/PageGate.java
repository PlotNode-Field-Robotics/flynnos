package com.flynnos.tv;

/**
 * Says whether a web view's "page finished" is about the page last asked for.
 * The one before (or about:blank, loaded when the web view is hidden) can
 * finish after the next was asked for: it has not started since. Plain Java,
 * so the build can test it (test/).
 */
final class PageGate {
    private boolean started;

    /** A load of {@code next} is about to begin in a view showing {@code current} (null: nothing). */
    void asked(String current, String next) {
        // a jump within the same page finishes without ever starting
        started = current != null && next.indexOf('#') >= 0 && page(current).equals(page(next));
    }

    void started(String url) {
        if (!"about:blank".equals(url)) started = true;
    }

    boolean answers(String loaded) {
        return started && !"about:blank".equals(loaded);
    }

    private static String page(String url) {
        int hash = url.indexOf('#');
        return hash < 0 ? url : url.substring(0, hash);
    }
}
