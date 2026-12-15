package com.flynnos.tv;

import android.content.Context;
import android.graphics.Color;
import android.os.Build;
import android.webkit.ValueCallback;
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

    /** Zoom in percent for the next load: 25 to 400, or 0 for the web view's own. */
    static void zoom(WebView web, int zoom) {
        web.setInitialScale(zoom);
    }

    /** True for a zoom the web view takes. */
    static boolean zoomOk(int zoom) {
        return zoom == 0 || (zoom >= 25 && zoom <= 400);
    }

    /**
     * After a page loads: with {@code bare}, asks a Home Assistant page for its
     * own kiosk mode (the {@code hass-kiosk-mode} event its frontend listens
     * for; other sites ignore it), a few times while the app starts; then
     * reports the page's width in CSS pixels.
     */
    static void settle(WebView web, boolean bare, ValueCallback<String> width) {
        String js = (bare ? KIOSK : "") + "window.innerWidth";
        web.evaluateJavascript(js, width);
    }

    private static final String KIOSK = "(function(){var n=0;function k(){window.dispatchEvent("
            + "new CustomEvent('hass-kiosk-mode',{detail:{enable:true}}));if(++n<20)setTimeout(k,500);}k();})();";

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
        // Pages lay out at the width the zoom gives them, not at the phone-like
        // width of a 2x screen (960 CSS pixels on a 1920 TV).
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        if (Build.VERSION.SDK_INT >= 26) NewApi.safeBrowsing(s);
        web.setBackgroundColor(Color.BLACK);
        return web;
    }
}
