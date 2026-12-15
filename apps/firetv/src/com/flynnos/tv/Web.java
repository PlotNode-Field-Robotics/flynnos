package com.flynnos.tv;

import android.content.Context;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.webkit.ValueCallback;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;

import java.util.Locale;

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

    /** Before a load: a page given a layout width (see settle) is shrunk to fit the screen; others load as they are. */
    static void prepare(WebView web, int width) {
        WebSettings s = web.getSettings();
        s.setUseWideViewPort(width > 0);
        s.setLoadWithOverviewMode(width > 0);
    }

    /** {@code scheme://host:port} of an address, or "" when it has none. */
    static String origin(String url) {
        Uri u = Uri.parse(url == null ? "" : url);
        if (u.getScheme() == null || u.getHost() == null) return "";
        int port = u.getPort();
        String scheme = u.getScheme().toLowerCase(Locale.ROOT);
        if (port == -1) port = "https".equals(scheme) ? 443 : 80;
        return scheme + "://" + u.getHost().toLowerCase(Locale.ROOT) + ":" + port;
    }

    /** True for a layout width the app takes: 0 (the page's own) or 320 to 3840 CSS pixels. */
    static boolean widthOk(int width) {
        return width == 0 || (width >= 320 && width <= 3840);
    }

    /**
     * After a page loads. With {@code width}, the page's viewport is set to that
     * many CSS pixels and the web view fits it to the screen: a 1920 TV at 2x
     * otherwise lays pages out 960 wide, and Home Assistant picks its narrow
     * layout. With {@code bare} or {@code fit}, {@link #SHAPE} runs in the page.
     * Then reports the page's width in CSS pixels, once the new layout settled.
     * Nothing is changed in a page that is not at the origin that was asked
     * for (a redirect elsewhere): {@code asked} and {@code loaded} are both
     * addresses.
     */
    static void settle(WebView web, String asked, String loaded, int width, boolean bare, boolean fit,
            ValueCallback<String> reported) {
        settle(web, asked, loaded, width, bare, fit, true, reported);
    }

    /**
     * As above. {@code stopWhenHidden} false: the shaping goes on while the
     * page says it is hidden, as it does in a screensaver's window (a
     * DreamService is no activity, so the web view is never resumed); the
     * caller ends it by destroying the web view.
     */
    static void settle(WebView web, String asked, String loaded, int width, boolean bare, boolean fit,
            boolean stopWhenHidden, ValueCallback<String> reported) {
        String o = origin(asked);
        StringBuilder js = new StringBuilder();
        if (o.isEmpty() || !o.equals(origin(loaded))) {
            width = 0;
            bare = false;
            fit = false;
        }
        if (width > 0) {
            js.append("(function(){var m=document.querySelector('meta[name=viewport]');")
                    .append("if(!m){m=document.createElement('meta');m.name='viewport';document.head.appendChild(m);}")
                    .append("m.setAttribute('content','width=").append(width).append("');})();");
        }
        if (bare || fit) {
            js.append(SHAPE).append("(").append(bare).append(",").append(fit).append(",")
                    .append(ListenService.quote(o.replaceFirst(":(80|443)$", ""))).append(",")
                    .append(stopWhenHidden).append(");");
        }
        js.append("0");
        web.evaluateJavascript(js.toString(), null);
        web.postDelayed(() -> web.evaluateJavascript("window.innerWidth", reported), width > 0 ? 400 : 0);
    }

    /**
     * Shapes a page for a TV, rechecked every 1.5 s since Home Assistant
     * draws late and its cards change. {@code bare}: Home Assistant's own
     * kiosk mode (the {@code hass-kiosk-mode} event its frontend listens for,
     * which hides the sidebar) and, inside its {@code hui-root}, its header
     * with the view tabs hidden. {@code fit}: the view (or, on other sites,
     * the body) scaled down, not laid out again, on black, until it fits the screen's
     * height. Other sites ignore what is Home Assistant's. It stops for good
     * once the page is hidden (when {@code watch}) or has left the origin it
     * was asked for.
     */
    static final String SHAPE = "(function(bare,fit,origin,watch){if(window.__flynnosShape)return;window.__flynnosShape=1;"
            + "function find(r,t,d){if(!r||d>12)return null;var e=r.querySelector(t);if(e)return e;"
            + "var a=r.querySelectorAll('*');for(var i=0;i<a.length;i++){if(a[i].shadowRoot){"
            + "var f=find(a[i].shadowRoot,t,d+1);if(f)return f;}}return null;}"
            + "var hr=null,n=0,t=0;function tick(){"
            + "if((watch&&document.hidden)||location.origin!==origin){clearInterval(t);return;}"
            + "if(bare&&n<20)window.dispatchEvent(new CustomEvent('hass-kiosk-mode',{detail:{enable:true}}));"
            + "if(!hr||!hr.isConnected)hr=find(document,'hui-root',0);var s=hr&&hr.shadowRoot;"
            + "if(bare&&s&&!s.getElementById('flynnos-bare')){var st=document.createElement('style');"
            + "st.id='flynnos-bare';st.textContent='.header{display:none!important}"
            + "hui-view-container,hui-view-container.has-tab-bar{padding-top:0!important;min-height:0!important}';"
            + "s.appendChild(st);}"
            + "if(fit){var v=(s&&s.querySelector('hui-view-container'))||document.body;"
            + "var h=v.offsetHeight,H=window.innerHeight,k=h>H?H/h:1;v.style.transformOrigin='top center';"
            + "v.style.transform=k<1?'scale('+k+')':'';var de=document.documentElement;de.style.overflow='hidden';"
            + "de.style.background='#000';if(document.body)document.body.style.background='#000';}"
            + "n++;}t=setInterval(tick,1500);tick();})";

    /**
     * Why the page itself could not load ("net::ERR_NAME_NOT_RESOLVED"), or
     * null when the error was a part of the page (a picture, a script) or a
     * load the app cut short with a newer one. These overloads are API 23,
     * so Fire OS 6 (API 25) has them.
     */
    static String loadError(WebResourceRequest req, WebResourceError err) {
        if (req == null || !req.isForMainFrame() || err == null) return null;
        CharSequence d = err.getDescription();
        String why = d == null || d.length() == 0 ? "error " + err.getErrorCode() : d.toString();
        if (why.contains("ERR_ABORTED")) return null;
        return "the TV could not load it: " + why;
    }

    /** As {@link #loadError}, for an HTTP error status on the page itself; null otherwise. */
    static String httpError(WebResourceRequest req, WebResourceResponse res) {
        if (req == null || !req.isForMainFrame() || res == null || res.getStatusCode() < 400) return null;
        String phrase = res.getReasonPhrase();
        return "the TV could not load it: HTTP " + res.getStatusCode()
                + (phrase == null || phrase.isEmpty() ? "" : " " + phrase);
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
