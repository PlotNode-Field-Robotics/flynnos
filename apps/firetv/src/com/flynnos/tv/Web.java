package com.flynnos.tv;

import android.content.Context;
import android.graphics.Color;
import android.os.Build;
import android.webkit.WebSettings;
import android.webkit.WebView;

/**
 * One way to make a web view, for the screen and the resting screen alike.
 * Both live in this app, so they share its cookies and site storage: a page
 * signed in to once on the screen stays signed in on the resting screen.
 */
final class Web {
    private Web() {
    }

    /** http or https only: no file, content or script addresses. */
    static boolean isWebAddress(String url) {
        return url.startsWith("http://") || url.startsWith("https://");
    }

    /** The file-URL switches are deprecated but still matter on Android 9 to 11. */
    @SuppressWarnings("deprecation")
    static WebView make(Context ctx) {
        WebView web = new WebView(ctx);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setAllowFileAccess(false);
        s.setAllowContentAccess(false);
        s.setAllowFileAccessFromFileURLs(false);
        s.setAllowUniversalAccessFromFileURLs(false);
        s.setMediaPlaybackRequiresUserGesture(false);
        if (Build.VERSION.SDK_INT >= 26) NewApi.safeBrowsing(s);
        web.setBackgroundColor(Color.BLACK);
        return web;
    }
}
