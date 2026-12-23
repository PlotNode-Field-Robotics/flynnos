package com.flynnos.tv;

import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Build;
import android.os.IBinder;
import android.os.SystemClock;
import android.util.Log;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledThreadPoolExecutor;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.Semaphore;

/**
 * Listens on the home network for what FlynnOS wants on the screen.
 *
 * <p>Order of a request: request line and headers (capped), the key, then the
 * body (capped per kind). Only a few requests run at once; each has one
 * deadline. The key is set while pairing is open: ADB opens it for two
 * minutes with a one-time code, and {@code POST /pair} must carry that code.
 */
public class ListenService extends Service {
    static final int PORT = 8765;
    static final String TAG = "FlynnOS";
    private static final long PAIR_WINDOW_MS = 120_000;
    private static final int MAX_CONNECTIONS = 4;
    private static final int MAX_HEADERS = 32;
    private static final int MAX_HEADER_BYTES = 16 * 1024;
    private static final long REQUEST_DEADLINE_MS = 30_000;
    /** A connection must have sent its request line (after the TLS handshake) by then. */
    private static final long FIRST_LINE_MS = 10_000;
    private static final int KB = 1024;
    private static final int MB = 1024 * 1024;
    private static final String REFUSED = "{\"ok\":false,\"error\":\"pairing refused\"}";

    private final Semaphore slots = new Semaphore(MAX_CONNECTIONS);
    private final ExecutorService pool = Executors.newFixedThreadPool(MAX_CONNECTIONS);
    /** Closes connections that are too slow, the TLS handshake included (see serve). */
    private final ScheduledThreadPoolExecutor watchdog = quietWatchdog();
    /** Pairing opens here, off the main thread: it may make the TLS key first. */
    private final ExecutorService pairing = Executors.newSingleThreadExecutor();
    private volatile ServerSocket server;
    private volatile boolean stopping;
    private volatile byte[] key;
    private String pairCode;
    private long pairUntil;

    /** One request that went over a limit; answered with its status. */
    private static final class Refused extends Exception {
        private static final long serialVersionUID = 1L;
        final int status;

        Refused(int status, String why) {
            super(why);
            this.status = status;
        }
    }

    /** One thread; a cancelled close leaves the queue at once, so it holds no finished socket. */
    private static ScheduledThreadPoolExecutor quietWatchdog() {
        ScheduledThreadPoolExecutor w = new ScheduledThreadPoolExecutor(1);
        w.setRemoveOnCancelPolicy(true);
        return w;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        startForeground(1, notification());
        key = loadKey();
        Thread t = new Thread(this::listen, "flynnos-listen");
        t.setDaemon(true);
        t.start();
    }

    /** Starts the listener: Android 8 and later need a foreground start, Fire OS 6 (Android 7.1) has none. */
    static void start(Context ctx) {
        Intent i = new Intent(ctx, ListenService.class);
        if (Build.VERSION.SDK_INT >= 26) NewApi.startForegroundService(ctx, i);
        else ctx.startService(i);
    }

    /** Notification channels came with Android 8; Fire OS 6 uses the older builder. */
    @SuppressWarnings("deprecation")
    private Notification notification() {
        Notification.Builder b;
        if (Build.VERSION.SDK_INT >= 26) {
            b = NewApi.quietBuilder(this, "listen", "FlynnOS");
        } else {
            b = new Notification.Builder(this).setPriority(Notification.PRIORITY_MIN);
        }
        return b.setContentTitle("FlynnOS")
                .setContentText("Ready to show things")
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setOngoing(true)
                .build();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String code = intent == null ? null : intent.getStringExtra("pair");
        if (code != null) {
            try {
                pairing.execute(() -> openPairing(code));
            } catch (RuntimeException e) {
                Log.w(TAG, "pairing not opened: the service is stopping");
            }
        }
        return START_STICKY;
    }

    /** Opens pairing for two minutes and logs the certificate's SHA-256 to pin (off the main thread). */
    private void openPairing(String code) {
        String tls = Tls.fingerprint();
        synchronized (this) {
            if (tls == null) {
                Log.w(TAG, "pairing not opened: this screen has no TLS certificate to pin");
            } else if (code.matches("[0-9a-f]{32,64}")) {
                pairCode = code;
                pairUntil = SystemClock.elapsedRealtime() + PAIR_WINDOW_MS;
                Log.i(TAG, "pairing open for two minutes; tls sha256 " + tls);
            } else {
                Log.w(TAG, "pairing not opened: the code must be 32 to 64 hex characters");
            }
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        stopping = true;
        try {
            if (server != null) server.close();
        } catch (IOException ignored) {
        }
        pool.shutdownNow();
        watchdog.shutdownNow();
        pairing.shutdownNow();
        super.onDestroy();
    }

    private void listen() {
        while (!stopping) {
            try (ServerSocket s = Tls.serverSocket()) {
                s.setReuseAddress(true);
                s.bind(new InetSocketAddress(PORT));
                server = s;
                acceptLoop(s);
            } catch (IOException | GeneralSecurityException e) {
                Log.w(TAG, "listener restarting: " + e.getClass().getSimpleName());
            }
            sleep(1000);
        }
    }

    private void acceptLoop(ServerSocket s) {
        while (!stopping && !s.isClosed()) {
            Socket c;
            try {
                c = s.accept();
            } catch (IOException e) {
                if (s.isClosed()) return;
                Log.w(TAG, "accept failed: " + e.getClass().getSimpleName());
                sleep(200);
                continue;
            }
            try {
                c.setSoTimeout(10_000);
            } catch (IOException e) {
                drop(c);
                continue;
            }
            if (!slots.tryAcquire()) {
                drop(c);
                continue;
            }
            try {
                pool.execute(() -> {
                    try {
                        serve(c);
                    } finally {
                        slots.release();
                    }
                });
            } catch (RuntimeException e) {
                slots.release();
                drop(c);
            }
        }
    }

    /**
     * Closes a connection unanswered: one too many (an answer would mean a TLS
     * handshake on the accept thread, which a stranger could stall), or one the
     * watchdog found too slow.
     */
    private static void drop(Socket c) {
        try {
            c.close();
        } catch (IOException ignored) {
        }
    }

    /**
     * One connection, with a watchdog: the socket is closed if its request line
     * (and so the TLS handshake) has not come in {@link #FIRST_LINE_MS}, and in
     * any case just after the request's deadline. Read timeouts alone would let
     * a stranger with no key hold every slot by dripping one byte at a time.
     */
    private void serve(Socket c) {
        long t0 = System.nanoTime();
        long deadline = SystemClock.elapsedRealtime() + REQUEST_DEADLINE_MS;
        AtomicBoolean started = new AtomicBoolean();
        ScheduledFuture<?> early;
        ScheduledFuture<?> late;
        try {
            early = watchdog.schedule(() -> {
                if (!started.get()) drop(c);
            }, FIRST_LINE_MS, TimeUnit.MILLISECONDS);
            late = watchdog.schedule(() -> drop(c), REQUEST_DEADLINE_MS + 2_000, TimeUnit.MILLISECONDS);
        } catch (RuntimeException e) {
            drop(c);
            return;
        }
        try {
            serve(c, t0, deadline, started);
        } finally {
            early.cancel(false);
            late.cancel(false);
        }
    }

    private void serve(Socket c, long t0, long deadline, AtomicBoolean started) {
        try (Socket sock = c) {
            sock.setSoTimeout(10_000);
            InputStream in = new BufferedInputStream(sock.getInputStream());
            OutputStream out = sock.getOutputStream();
            try {
                handle(in, out, t0, deadline, started);
            } catch (Refused r) {
                reply(out, r.status, "{\"ok\":false,\"error\":" + quote(r.getMessage()) + "}");
            } catch (OutOfMemoryError e) {
                reply(out, 422, "{\"ok\":false,\"error\":\"too big for this screen's memory\"}");
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            } catch (RuntimeException e) {
                // uncaught, it would end the app
                Log.w(TAG, "request broke: " + e.getClass().getSimpleName());
                reply(out, 500, "{\"ok\":false,\"error\":\"the screen could not do that\"}");
            }
        } catch (IOException e) {
            Log.w(TAG, "request failed: " + e.getClass().getSimpleName());
        } catch (OutOfMemoryError e) {
            Log.w(TAG, "out of memory in a request");
        }
    }

    private void handle(InputStream in, OutputStream out, long t0, long deadline, AtomicBoolean started)
            throws IOException, Refused, InterruptedException {
        int[] budget = {MAX_HEADER_BYTES};
        String line = readLine(in, budget, deadline);
        if (line == null) return;
        started.set(true);
        String[] parts = line.split(" ");
        if (parts.length != 3 || !parts[1].startsWith("/") || parts[1].startsWith("//")) {
            throw new Refused(400, "bad request");
        }
        String method = parts[0];
        Uri uri = Uri.parse("http://x" + parts[1]);
        String path = uri.getPath() == null ? "" : uri.getPath();
        Map<String, String> headers = new HashMap<>();
        for (int count = 0; ; count++) {
            String h = readLine(in, budget, deadline);
            if (h == null || h.isEmpty()) break;
            if (count >= MAX_HEADERS) throw new Refused(431, "too many headers");
            int i = h.indexOf(':');
            if (i > 0) headers.put(h.substring(0, i).trim().toLowerCase(Locale.ROOT), h.substring(i + 1).trim());
        }
        long length;
        try {
            length = Long.parseLong(headers.getOrDefault("content-length", "0"));
        } catch (NumberFormatException e) {
            throw new Refused(400, "bad length");
        }
        if (length < 0) throw new Refused(400, "bad length");

        if ("POST".equals(method) && "/pair".equals(path)) {
            if (length > 128) {
                reply(out, 403, REFUSED);
                return;
            }
            pair(out, readBody(in, (int) length, deadline));
            return;
        }
        if (!keyMatches(headers.getOrDefault("x-flynnos-key", ""))) {
            throw new Refused(403, "wrong key");
        }
        if ("GET".equals(method) && "/ping".equals(path)) {
            if (length != 0) throw new Refused(413, "too big");
            String rest = RestDream.page(this);
            reply(out, 200, "{\"ok\":true,\"front\":" + ScreenActivity.isFront() + ",\"resting\":" + RestDream.isResting()
                    + ",\"rest\":" + (rest == null ? "null" : quote(rest)) + ",\"api\":" + Build.VERSION.SDK_INT + "}");
            return;
        }
        if (!"POST".equals(method)) throw new Refused(405, "use POST");
        long cap = cap(path);
        if (cap < 0) throw new Refused(404, "unknown");
        if (length > cap) throw new Refused(413, "too big: at most " + cap + " bytes here");
        byte[] body = readBody(in, (int) length, deadline);

        switch (path) {
            case "/home":
                startActivity(new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                reply(out, 200, "{\"ok\":true,\"total_ms\":" + ms(t0) + "}");
                return;
            case "/show/youtube":
                youtube(out, new String(body, StandardCharsets.UTF_8).trim(), t0);
                return;
            case "/show/picture":
                Bitmap b = Pictures.decode(body, ScreenActivity.screenSize(this));
                if (b == null) throw new Refused(422, "not a picture this screen can read");
                show(out, Command.picture(b), t0, deadline);
                return;
            case "/show/pdf":
                int page;
                try {
                    String p = uri.getQueryParameter("page");
                    page = p == null ? 1 : Integer.parseInt(p);
                } catch (NumberFormatException e) {
                    throw new Refused(400, "bad page");
                }
                Pdfs.Page pg = Pdfs.render(this, body, page, ScreenActivity.screenSize(this));
                if (pg.error != null) throw new Refused(422, pg.error);
                show(out, Command.pdf(pg.bitmap, pg.pages), t0, deadline);
                return;
            case "/show/text":
                show(out, Command.text(new String(body, StandardCharsets.UTF_8)), t0, deadline);
                return;
            case "/show/web":
                show(out, Command.web(new String(body, StandardCharsets.UTF_8).trim(), width(uri), flag(uri, "bare"), flag(uri, "fit")), t0, deadline);
                return;
            case "/rest":
                rest(out, new String(body, StandardCharsets.UTF_8).trim(), width(uri), flag(uri, "bare"), flag(uri, "fit"));
                return;
            default:
                throw new Refused(404, "unknown");
        }
    }

    /** The most body bytes each request may carry; -1: no such request. */
    private static long cap(String path) {
        switch (path) {
            case "/home":
                return 0;
            case "/show/youtube":
            case "/show/web":
            case "/rest":
                return 8 * KB;
            case "/show/text":
                return MB;
            case "/show/picture":
            case "/show/pdf":
                return 20 * MB;
            default:
                return -1;
        }
    }

    private void show(OutputStream out, Command cmd, long t0, long deadline) throws IOException, InterruptedException {
        ScreenActivity.submit(this, cmd);
        long wait = Math.max(1, deadline - SystemClock.elapsedRealtime());
        if (!cmd.await(wait)) {
            ScreenActivity.cancel(cmd);
            reply(out, 504, "{\"ok\":false,\"error\":\"the screen did not draw in time\"}");
            return;
        }
        if (cmd.error() != null) {
            reply(out, 422, "{\"ok\":false,\"error\":" + quote(cmd.error()) + "}");
            return;
        }
        String pages = (cmd.pages() > 0 ? ",\"pages\":" + cmd.pages() : "")
                + (cmd.cssWidth() > 0 ? ",\"css_width\":" + cmd.cssWidth() : "");
        reply(out, 200, "{\"ok\":true,\"drawn_ms\":" + cmd.drawnMs() + pages + ",\"total_ms\":" + ms(t0) + "}");
    }

    private void youtube(OutputStream out, String url, long t0) throws IOException, Refused {
        Uri u = Uri.parse(url);
        String host = u.getHost() == null ? "" : u.getHost();
        boolean youtube = host.equals("www.youtube.com") || host.equals("youtube.com") || host.equals("youtu.be");
        if (!"https".equals(u.getScheme()) || !youtube || u.getUserInfo() != null || url.indexOf('\\') >= 0
                || u.getPort() != -1) {
            throw new Refused(400, "not a YouTube link");
        }
        Intent i = new Intent(Intent.ACTION_VIEW, u)
                .setClassName("com.amazon.firetv.youtube", "dev.cobalt.app.MainActivity")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            startActivity(i);
        } catch (RuntimeException e) {
            throw new Refused(422, "YouTube app did not start");
        }
        reply(out, 200, "{\"ok\":true,\"total_ms\":" + ms(t0) + "}");
    }

    /** Sets the page the resting screen shows (an http or https address); empty clears it. */
    private void rest(OutputStream out, String url, int width, boolean bare, boolean fit) throws IOException, Refused {
        if (!url.isEmpty() && !Web.isWebAddress(url)) throw new Refused(400, "not a web address");
        if (!RestDream.setPage(this, url, width, bare, fit)) throw new Refused(500, "could not save it");
        reply(out, 200, "{\"ok\":true,\"rest\":" + (url.isEmpty() ? "null" : quote(url)) + "}");
    }

    /** {@code ?width=N}: lay the page out N CSS pixels wide, 320 to 3840; absent: the page's own. */
    private static int width(Uri uri) throws Refused {
        String w = uri.getQueryParameter("width");
        if (w == null) return 0;
        try {
            int n = Integer.parseInt(w);
            if (n > 0 && Web.widthOk(n)) return n;
        } catch (NumberFormatException ignored) {
        }
        throw new Refused(400, "width is 320 to 3840 CSS pixels");
    }

    /** {@code ?bare=1}: hide the site's own menus (Home Assistant); {@code ?fit=1}: scale to the screen's height. */
    private static boolean flag(Uri uri, String name) {
        return "1".equals(uri.getQueryParameter(name));
    }

    /** Body: the one-time code, a new line, the new key (64 hex characters). */
    private synchronized void pair(OutputStream out, byte[] body) throws IOException {
        String[] lines = new String(body, StandardCharsets.UTF_8).trim().split("\n");
        boolean open = pairCode != null && SystemClock.elapsedRealtime() <= pairUntil;
        boolean ok = open && lines.length == 2
                && MessageDigest.isEqual(pairCode.getBytes(StandardCharsets.UTF_8),
                        lines[0].trim().getBytes(StandardCharsets.UTF_8))
                && lines[1].trim().matches("[0-9a-f]{64}");
        if (!ok) {
            reply(out, 403, REFUSED);
            return;
        }
        byte[] k = lines[1].trim().getBytes(StandardCharsets.UTF_8);
        File tmp = new File(getFilesDir(), "key.new");
        try (FileOutputStream o = new FileOutputStream(tmp)) {
            o.write(k);
            o.getFD().sync();
        }
        if (!tmp.renameTo(new File(getFilesDir(), "key"))) {
            reply(out, 500, "{\"ok\":false,\"error\":\"could not save the key\"}");
            return;
        }
        key = k;
        pairCode = null;
        pairUntil = 0;
        Log.i(TAG, "paired");
        reply(out, 200, "{\"ok\":true}");
    }

    private byte[] loadKey() {
        try {
            File f = new File(getFilesDir(), "key");
            if (!f.exists() || f.length() > 256) return null;
            byte[] b = new byte[(int) f.length()];
            try (FileInputStream in = new FileInputStream(f)) {
                int off = 0;
                while (off < b.length) {
                    int n = in.read(b, off, b.length - off);
                    if (n < 0) return null;
                    off += n;
                }
            }
            return b;
        } catch (IOException e) {
            return null;
        }
    }

    private boolean keyMatches(String given) {
        byte[] want = key;
        return want != null && !given.isEmpty()
                && MessageDigest.isEqual(want, given.getBytes(StandardCharsets.UTF_8));
    }

    private static long ms(long t0) {
        return (System.nanoTime() - t0) / 1_000_000;
    }

    private static void sleep(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    static String quote(String s) {
        StringBuilder b = new StringBuilder("\"");
        for (char ch : s.toCharArray()) {
            if (ch == '"' || ch == '\\') b.append('\\').append(ch);
            else if (ch < 0x20) b.append(' ');
            else b.append(ch);
        }
        return b.append('"').toString();
    }

    private static String readLine(InputStream in, int[] budget, long deadline) throws IOException, Refused {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        for (int ch; ; ) {
            if (SystemClock.elapsedRealtime() > deadline) throw new Refused(408, "too slow");
            try {
                ch = in.read();
            } catch (SocketTimeoutException e) {
                throw new Refused(408, "too slow");
            }
            if (ch == -1) return b.size() == 0 ? null : b.toString("UTF-8");
            if (--budget[0] < 0) throw new Refused(431, "headers too big");
            if (ch == '\n') return b.toString("UTF-8").replace("\r", "");
            b.write(ch);
        }
    }

    private static byte[] readBody(InputStream in, int length, long deadline) throws IOException, Refused {
        byte[] body = new byte[length];
        int off = 0;
        while (off < length) {
            if (SystemClock.elapsedRealtime() > deadline) throw new Refused(408, "too slow");
            int n;
            try {
                n = in.read(body, off, length - off);
            } catch (SocketTimeoutException e) {
                throw new Refused(408, "too slow");
            }
            if (n < 0) throw new IOException("short body");
            off += n;
        }
        return body;
    }

    static void reply(OutputStream out, int status, String json) throws IOException {
        byte[] b = json.getBytes(StandardCharsets.UTF_8);
        String head = "HTTP/1.1 " + status + " X\r\nContent-Type: application/json\r\nContent-Length: " + b.length
                + "\r\nConnection: close\r\n\r\n";
        out.write(head.getBytes(StandardCharsets.UTF_8));
        out.write(b);
        out.flush();
    }
}
