package com.flynnos.tv;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Choreographer;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.ScrollView;
import android.widget.TextView;

import java.util.concurrent.atomic.AtomicReference;

/**
 * The full screen: one picture, PDF page, text or web page at a time. Pictures
 * and pages arrive already decoded, so the screen's thread only puts them up.
 */
public class ScreenActivity extends Activity {
    private static final AtomicReference<Command> PENDING = new AtomicReference<>();
    private static volatile ScreenActivity front;

    private FrameLayout root;
    private ImageView image;
    private ScrollView textScroll;
    private TextView text;
    private WebView web;
    private Command webWaiting;
    private final PageGate gate = new PageGate();

    static boolean isFront() {
        return front != null;
    }

    /** Called from the listener: shows now if the screen is in front, else brings it to the front. */
    static void submit(Context ctx, Command cmd) {
        Command old = PENDING.getAndSet(cmd);
        if (old != null) old.failed("replaced by a newer request");
        ScreenActivity a = front;
        if (a != null) {
            a.runOnUiThread(a::takePending);
        } else {
            ctx.startActivity(new Intent(ctx, ScreenActivity.class)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT));
        }
    }

    /** A request that timed out is not shown later. */
    static void cancel(Command cmd) {
        PENDING.compareAndSet(cmd, null);
    }

    /** Width and height of the screen in pixels. */
    @SuppressWarnings("deprecation")
    static int[] screenSize(Context ctx) {
        DisplayMetrics m = new DisplayMetrics();
        ((WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE)).getDefaultDisplay().getRealMetrics(m);
        return new int[] {Math.max(1, m.widthPixels), Math.max(1, m.heightPixels)};
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        wakeScreen();
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        image = new ImageView(this);
        image.setScaleType(ImageView.ScaleType.FIT_CENTER);
        root.addView(image, full());
        text = new TextView(this);
        text.setTextColor(Color.WHITE);
        text.setTextSize(TypedValue.COMPLEX_UNIT_SP, 26);
        text.setLineSpacing(0, 1.25f);
        int pad = dp(64);
        text.setPadding(pad, pad / 2, pad, pad);
        textScroll = new ScrollView(this);
        textScroll.setBackgroundColor(Color.rgb(11, 22, 32));
        textScroll.addView(text);
        root.addView(textScroll, full());
        textScroll.setVisibility(View.GONE);
        setContentView(root);
        ListenService.start(this);
    }

    @Override
    protected void onResume() {
        super.onResume();
        front = this;
        immersive();
        takePending();
    }

    @Override
    protected void onPause() {
        if (front == this) front = null;
        super.onPause();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        takePending();
    }

    @Override
    protected void onDestroy() {
        if (web != null) {
            root.removeView(web);
            web.destroy();
        }
        Pdfs.close();
        super.onDestroy();
    }

    private void takePending() {
        Command cmd = PENDING.getAndSet(null);
        if (cmd == null) return;
        try {
            switch (cmd.kind) {
                case "picture":
                case "pdf":
                    only(image);
                    image.setBackgroundColor("pdf".equals(cmd.kind) ? Color.rgb(40, 40, 40) : Color.BLACK);
                    image.setImageBitmap(cmd.bitmap);
                    afterDraw(cmd);
                    break;
                case "text":
                    text.setText(cmd.text);
                    only(textScroll);
                    textScroll.scrollTo(0, 0);
                    afterDraw(cmd);
                    break;
                case "web":
                    showWeb(cmd);
                    break;
                default:
                    cmd.failed("unknown kind");
            }
        } catch (RuntimeException | OutOfMemoryError e) {
            cmd.failed("could not show it: " + e.getClass().getSimpleName());
        }
    }

    private void showWeb(Command cmd) {
        String url = cmd.text;
        if (!Web.isWebAddress(url)) {
            cmd.failed("not a web address");
            return;
        }
        if (web == null) {
            web = Web.make(this);
            web.setWebViewClient(new WebViewClient() {
                @Override
                public void onPageStarted(WebView view, String started, Bitmap favicon) {
                    gate.started(started);
                }

                @Override
                public void onPageFinished(WebView view, String loaded) {
                    if (!gate.answers(loaded)) return;
                    Command w = webWaiting;
                    webWaiting = null;
                    if (w == null) return;
                    Web.settle(view, w.text, loaded, w.width, w.bare, w.fit, width -> {
                        try {
                            w.cssWidth(Integer.parseInt(width));
                        } catch (NumberFormatException ignored) {
                        }
                        afterDraw(w);
                    });
                }

                @Override
                public void onReceivedError(WebView view, WebResourceRequest req, WebResourceError err) {
                    loadFailed(Web.loadError(req, err));
                }

                @Override
                public void onReceivedHttpError(WebView view, WebResourceRequest req, WebResourceResponse res) {
                    loadFailed(Web.httpError(req, res));
                }
            });
            root.addView(web, full());
        }
        Command old = webWaiting;
        if (old != null) old.failed("replaced by a newer request");
        webWaiting = cmd;
        only(web);
        Web.prepare(web, cmd.width);
        gate.asked(web.getUrl(), url);
        web.loadUrl(url);
    }

    /**
     * The page asked for did not load (no such name, connection refused, an
     * HTTP error): the request fails with why, and the web view's own error
     * page is not left on the screen, which goes black instead. {@code why}
     * null: not an error of the page itself.
     */
    private void loadFailed(String why) {
        Command w = webWaiting;
        if (why == null || w == null) return;
        webWaiting = null;
        w.failed(why);
        only(image);
    }

    /** Answers the request once the new picture has really reached the screen. */
    private void afterDraw(Command cmd) {
        if (Build.VERSION.SDK_INT >= 29) {
            NewApi.afterFrameCommit(root, cmd::drawn);
        } else {
            Choreographer.getInstance().postFrameCallback(t ->
                    Choreographer.getInstance().postFrameCallback(t2 -> cmd.drawn()));
        }
    }

    private void only(View v) {
        image.setVisibility(v == image ? View.VISIBLE : View.GONE);
        textScroll.setVisibility(v == textScroll ? View.VISIBLE : View.GONE);
        if (v != web && webWaiting != null) {
            // a page that never got its turn on the screen is not answered as drawn
            webWaiting.failed("replaced by a newer request");
            webWaiting = null;
        }
        if (web != null && v != web && web.getVisibility() == View.VISIBLE) {
            // a hidden page stops: no shaper, no video, nothing running behind
            web.loadUrl("about:blank");
        }
        if (web != null) web.setVisibility(v == web ? View.VISIBLE : View.GONE);
        if (v != image) image.setImageDrawable(null);
    }

    /**
     * Something sent to the screen should be seen: the window wakes a dozing
     * display (HDMI-CEC then turns the TV on) and keeps it awake while shown.
     * The window flags, not setTurnScreenOn: Fire OS 6 is API 25.
     */
    @SuppressWarnings("deprecation")
    private void wakeScreen() {
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
                | WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON
                | WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED);
    }

    /** The old calls on purpose: the Fire devices run Android 9 to 11. */
    @SuppressWarnings("deprecation")
    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private static FrameLayout.LayoutParams full() {
        return new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
    }
}
