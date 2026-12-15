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

    /** True for a layout width the app takes: 0 (the page's own) or 320 to 3840 CSS pixels. */
    static boolean widthOk(int width) {
        return width == 0 || (width >= 320 && width <= 3840);
    }

    /**
     * After a page loads. With {@code width}, the page's viewport is set to that
     * many CSS pixels and the web view fits it to the screen: a 1920 TV at 2x
     * otherwise lays pages out 960 wide, and Home Assistant picks its narrow
     * layout. With {@code bare}, asks a Home Assistant page for its own kiosk
     * mode (the {@code hass-kiosk-mode} event its frontend listens for; other
     * sites ignore it), a few times while it starts. Then reports the page's
     * width in CSS pixels, once the new layout has settled.
     */
    static void settle(WebView web, int width, boolean bare, ValueCallback<String> reported) {
        StringBuilder js = new StringBuilder();
        if (width > 0) {
            js.append("(function(){var m=document.querySelector('meta[name=viewport]');")
                    .append("if(!m){m=document.createElement('meta');m.name='viewport';document.head.appendChild(m);}")
                    .append("m.setAttribute('content','width=").append(width).append("');})();");
        }
        if (bare) js.append(KIOSK);
        js.append("0");
        web.evaluateJavascript(js.toString(), null);
        web.postDelayed(() -> web.evaluateJavascript("window.innerWidth", reported), width > 0 ? 400 : 0);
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
        // A page given a wider layout (see settle) is shrunk to fit the screen.
        s.setUseWideViewPort(true);
        s.setLoadWithOverviewMode(true);
        if (Build.VERSION.SDK_INT >= 26) NewApi.safeBrowsing(s);
        web.setBackgroundColor(Color.BLACK);
        return web;
    }
}
