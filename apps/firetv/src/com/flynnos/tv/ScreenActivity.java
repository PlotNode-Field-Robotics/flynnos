package com.flynnos.tv;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.pdf.PdfRenderer;
import android.os.Build;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Choreographer;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicReference;

/** The full screen: shows one picture, PDF page, text or web page at a time. */
public class ScreenActivity extends Activity {
    private static final AtomicReference<Command> PENDING = new AtomicReference<>();
    private static volatile ScreenActivity front;

    private FrameLayout root;
    private ImageView image;
    private ScrollView textScroll;
    private TextView text;
    private WebView web;
    private PdfRenderer pdf;
    private ParcelFileDescriptor pdfFd;
    private int pdfPage;
    private Command webWaiting;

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

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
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
        startForegroundService(new Intent(this, ListenService.class));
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
        closePdf();
        if (web != null) web.destroy();
        super.onDestroy();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (pdf != null && image.getVisibility() == View.VISIBLE) {
            if (keyCode == KeyEvent.KEYCODE_DPAD_RIGHT && pdfPage + 1 < pdf.getPageCount()) {
                renderPage(pdfPage + 1);
                return true;
            }
            if (keyCode == KeyEvent.KEYCODE_DPAD_LEFT && pdfPage > 0) {
                renderPage(pdfPage - 1);
                return true;
            }
        }
        return super.onKeyDown(keyCode, event);
    }

    private void takePending() {
        Command cmd = PENDING.getAndSet(null);
        if (cmd == null) return;
        try {
            switch (cmd.kind) {
                case "picture":
                    showPicture(cmd);
                    break;
                case "pdf":
                    showPdf(cmd);
                    break;
                case "text":
                    showText(cmd);
                    break;
                case "web":
                    showWeb(cmd);
                    break;
                default:
                    cmd.failed("unknown kind");
            }
        } catch (IOException | RuntimeException e) {
            cmd.failed("could not show it: " + e.getClass().getSimpleName());
        }
    }

    private void showPicture(Command cmd) {
        BitmapFactory.Options o = new BitmapFactory.Options();
        o.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(cmd.body, 0, cmd.body.length, o);
        if (o.outWidth <= 0) {
            cmd.failed("not a picture this screen can read");
            return;
        }
        DisplayMetrics m = metrics();
        int sample = 1;
        while (o.outWidth / (sample * 2) >= m.widthPixels && o.outHeight / (sample * 2) >= m.heightPixels) sample *= 2;
        o = new BitmapFactory.Options();
        o.inSampleSize = sample;
        Bitmap b = BitmapFactory.decodeByteArray(cmd.body, 0, cmd.body.length, o);
        closePdf();
        only(image);
        image.setBackgroundColor(Color.BLACK);
        image.setImageBitmap(b);
        afterDraw(cmd, -1);
    }

    private void showPdf(Command cmd) throws IOException {
        if (cmd.body.length > 0) {
            closePdf();
            File f = new File(getCacheDir(), "shown.pdf");
            try (FileOutputStream o = new FileOutputStream(f)) {
                o.write(cmd.body);
            }
            pdfFd = ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY);
            pdf = new PdfRenderer(pdfFd);
        } else if (pdf == null) {
            cmd.failed("no PDF is open: send one");
            return;
        }
        int page = cmd.page - 1;
        if (page < 0 || page >= pdf.getPageCount()) {
            cmd.failed("no page " + cmd.page + ": the PDF has " + pdf.getPageCount());
            return;
        }
        only(image);
        image.setBackgroundColor(Color.rgb(40, 40, 40));
        renderPage(page);
        afterDraw(cmd, pdf.getPageCount());
    }

    private void renderPage(int index) {
        DisplayMetrics m = metrics();
        PdfRenderer.Page p = pdf.openPage(index);
        float scale = Math.min((float) m.widthPixels / p.getWidth(), (float) m.heightPixels / p.getHeight());
        int w = Math.max(1, Math.round(p.getWidth() * scale));
        int h = Math.max(1, Math.round(p.getHeight() * scale));
        Bitmap b = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        b.eraseColor(Color.WHITE);
        p.render(b, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY);
        p.close();
        pdfPage = index;
        image.setImageBitmap(b);
    }

    private void showText(Command cmd) {
        closePdf();
        text.setText(new String(cmd.body, StandardCharsets.UTF_8));
        only(textScroll);
        textScroll.scrollTo(0, 0);
        afterDraw(cmd, -1);
    }

    private void showWeb(Command cmd) {
        String url = new String(cmd.body, StandardCharsets.UTF_8).trim();
        if (!(url.startsWith("http://") || url.startsWith("https://"))) {
            cmd.failed("not a web address");
            return;
        }
        closePdf();
        if (web == null) {
            web = new WebView(this);
            web.getSettings().setJavaScriptEnabled(true);
            web.getSettings().setDomStorageEnabled(true);
            web.getSettings().setMediaPlaybackRequiresUserGesture(false);
            web.setBackgroundColor(Color.BLACK);
            web.setWebViewClient(new WebViewClient() {
                @Override
                public void onPageFinished(WebView view, String loaded) {
                    Command w = webWaiting;
                    webWaiting = null;
                    if (w != null) afterDraw(w, -1);
                }
            });
            root.addView(web, full());
        }
        Command old = webWaiting;
        if (old != null) old.failed("replaced by a newer request");
        webWaiting = cmd;
        only(web);
        web.loadUrl(url);
    }

    /** Answers the request once the new picture has really reached the screen. */
    private void afterDraw(Command cmd, int pages) {
        if (Build.VERSION.SDK_INT >= 29) {
            root.getViewTreeObserver().registerFrameCommitCallback(() -> cmd.drawn(pages));
            root.invalidate();
        } else {
            Choreographer.getInstance().postFrameCallback(t ->
                    Choreographer.getInstance().postFrameCallback(t2 -> cmd.drawn(pages)));
        }
    }

    private void only(View v) {
        image.setVisibility(v == image ? View.VISIBLE : View.GONE);
        textScroll.setVisibility(v == textScroll ? View.VISIBLE : View.GONE);
        if (web != null) web.setVisibility(v == web ? View.VISIBLE : View.GONE);
        if (v != image) image.setImageDrawable(null);
    }

    private void closePdf() {
        try {
            if (pdf != null) pdf.close();
            if (pdfFd != null) pdfFd.close();
        } catch (IOException ignored) {
        }
        pdf = null;
        pdfFd = null;
    }

    /** The old calls on purpose: the Fire devices run Android 9 to 11. */
    @SuppressWarnings("deprecation")
    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
    }

    @SuppressWarnings("deprecation")
    private DisplayMetrics metrics() {
        DisplayMetrics m = new DisplayMetrics();
        getWindowManager().getDefaultDisplay().getRealMetrics(m);
        return m;
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private static FrameLayout.LayoutParams full() {
        return new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
    }
}
