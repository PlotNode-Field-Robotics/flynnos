package com.flynnos.tv;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.service.dreams.DreamService;
import android.util.TypedValue;
import android.view.ContextThemeWrapper;
import android.view.Gravity;
import android.view.ViewGroup;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.TextView;

/**
 * The resting screen: what the TV shows when it sits idle, in place of the
 * stock slideshow. It shows one web page (set with {@code POST /rest}, for
 * example a Home Assistant dashboard) full screen; any remote key ends it.
 * Chosen over ADB with {@code settings put secure screensaver_components}.
 */
public class RestDream extends DreamService {
    private static final String PREFS = "rest";
    private static final String PAGE = "page";
    private static final String WIDTH = "width";
    private static final String BARE = "bare";
    private static final String FIT = "fit";
    private static volatile boolean resting;

    private WebView web;

    static boolean isResting() {
        return resting;
    }

    static String page(Context ctx) {
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(PAGE, null);
    }

    /** Saves the page to rest on, its width, bare and fit choices; empty removes it. True once it is on disk. */
    static boolean setPage(Context ctx, String url, int width, boolean bare, boolean fit) {
        SharedPreferences.Editor e = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit();
        if (url.isEmpty()) e.remove(PAGE).remove(WIDTH).remove(BARE).remove(FIT);
        else e.putString(PAGE, url).putInt(WIDTH, width).putBoolean(BARE, bare).putBoolean(FIT, fit);
        return e.commit();
    }

    @Override
    public void onAttachedToWindow() {
        super.onAttachedToWindow();
        setInteractive(false);
        setFullscreen(true);
        setScreenBright(true);
        String url = page(this);
        if (url == null || !Web.isWebAddress(url)) {
            plain();
            return;
        }
        SharedPreferences p = getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        int width = p.getInt(WIDTH, 0);
        boolean bare = p.getBoolean(BARE, false);
        boolean fit = p.getBoolean(FIT, false);
        // a dream has no activity theme: the screen's own dark one, so pages
        // that follow prefers-color-scheme (Home Assistant) draw dark, as shown
        web = Web.make(new ContextThemeWrapper(this, android.R.style.Theme_Black_NoTitleBar_Fullscreen));
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String loaded) {
                Web.settle(view, url, loaded, Web.widthOk(width) ? width : 0, bare, fit, false,
                        w -> view.evaluateJavascript("document.visibilityState+' '+innerWidth+'x'+innerHeight",
                                s -> android.util.Log.i(ListenService.TAG, "resting page shaped: " + s)));
            }

            @Override
            public void onReceivedError(WebView view, WebResourceRequest req, WebResourceError err) {
                failed(Web.loadError(req, err));
            }

            @Override
            public void onReceivedHttpError(WebView view, WebResourceRequest req, WebResourceResponse res) {
                failed(Web.httpError(req, res));
            }
        });
        setContentView(web);
        Web.prepare(web, Web.widthOk(width) ? width : 0);
        web.loadUrl(url);
    }

    /** The plain resting screen: the name on black. */
    private void plain() {
        TextView t = new TextView(this);
        t.setText("FlynnOS");
        t.setTextColor(Color.rgb(120, 140, 160));
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 32);
        t.setGravity(Gravity.CENTER);
        t.setBackgroundColor(Color.BLACK);
        setContentView(t);
    }

    /** The resting page did not load: the plain screen, not the web view's error page. */
    private void failed(String why) {
        if (why == null || web == null) return;
        android.util.Log.w(ListenService.TAG, "resting page: " + why);
        WebView w = web;
        web = null;
        plain();
        // not from inside its own callback
        new android.os.Handler(android.os.Looper.getMainLooper()).post(w::destroy);
    }

    @Override
    public void onDreamingStarted() {
        super.onDreamingStarted();
        resting = true;
    }

    @Override
    public void onDreamingStopped() {
        resting = false;
        super.onDreamingStopped();
    }

    @Override
    public void onDetachedFromWindow() {
        resting = false;
        if (web != null) {
            if (web.getParent() instanceof ViewGroup) ((ViewGroup) web.getParent()).removeView(web);
            web.destroy();
            web = null;
        }
        super.onDetachedFromWindow();
    }
}
