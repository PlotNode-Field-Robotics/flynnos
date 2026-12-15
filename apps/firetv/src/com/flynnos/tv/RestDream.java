package com.flynnos.tv;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.service.dreams.DreamService;
import android.util.TypedValue;
import android.view.Gravity;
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
    private static final String ZOOM = "zoom";
    private static final String BARE = "bare";
    private static volatile boolean resting;

    private WebView web;

    static boolean isResting() {
        return resting;
    }

    static String page(Context ctx) {
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(PAGE, null);
    }

    /** Saves the page to rest on, its zoom and bare choice; empty removes it. True once it is on disk. */
    static boolean setPage(Context ctx, String url, int zoom, boolean bare) {
        SharedPreferences.Editor e = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit();
        if (url.isEmpty()) e.remove(PAGE).remove(ZOOM).remove(BARE);
        else e.putString(PAGE, url).putInt(ZOOM, zoom).putBoolean(BARE, bare);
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
            TextView t = new TextView(this);
            t.setText("FlynnOS");
            t.setTextColor(Color.rgb(120, 140, 160));
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 32);
            t.setGravity(Gravity.CENTER);
            t.setBackgroundColor(Color.BLACK);
            setContentView(t);
            return;
        }
        SharedPreferences p = getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        int zoom = p.getInt(ZOOM, 0);
        boolean bare = p.getBoolean(BARE, false);
        web = Web.make(this);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String loaded) {
                Web.settle(view, bare, null);
            }
        });
        setContentView(web);
        Web.zoom(web, Web.zoomOk(zoom) ? zoom : 0);
        web.loadUrl(url);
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
            web.destroy();
            web = null;
        }
        super.onDetachedFromWindow();
    }
}
