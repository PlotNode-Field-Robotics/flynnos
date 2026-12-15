package com.flynnos.tv;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.net.Uri;
import android.os.IBinder;
import android.os.SystemClock;
import android.util.Log;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.MessageDigest;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/**
 * Listens on the home network for what FlynnOS wants on the screen.
 * Every request carries the screen's key; the key is set once while
 * pairing is open (opened over ADB, for two minutes).
 */
public class ListenService extends Service {
    static final int PORT = 8765;
    static final String TAG = "FlynnOS";
    private static final int MAX_BODY = 64 * 1024 * 1024;
    private static final long PAIR_WINDOW_MS = 120_000;

    private volatile ServerSocket server;
    private volatile long pairUntil;

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel("listen", "FlynnOS", NotificationManager.IMPORTANCE_MIN));
        Notification n = new Notification.Builder(this, "listen")
                .setContentTitle("FlynnOS")
                .setContentText("Ready to show things")
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setOngoing(true)
                .build();
        startForeground(1, n);
        Thread t = new Thread(this::listen, "flynnos-listen");
        t.setDaemon(true);
        t.start();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && intent.getBooleanExtra("pair", false)) {
            pairUntil = SystemClock.elapsedRealtime() + PAIR_WINDOW_MS;
            Log.i(TAG, "pairing open for two minutes");
        }
        return START_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        try {
            if (server != null) server.close();
        } catch (IOException ignored) {
        }
        super.onDestroy();
    }

    private void listen() {
        try (ServerSocket s = new ServerSocket(PORT)) {
            server = s;
            while (!s.isClosed()) {
                Socket c = s.accept();
                Thread t = new Thread(() -> serve(c), "flynnos-request");
                t.setDaemon(true);
                t.start();
            }
        } catch (IOException e) {
            Log.w(TAG, "listener stopped: " + e.getClass().getSimpleName());
        }
    }

    private void serve(Socket c) {
        long t0 = System.nanoTime();
        try (Socket sock = c) {
            sock.setSoTimeout(30_000);
            InputStream in = new BufferedInputStream(sock.getInputStream());
            OutputStream out = sock.getOutputStream();
            String line = readLine(in);
            if (line == null) return;
            String[] parts = line.split(" ");
            if (parts.length < 2) {
                reply(out, 400, "{\"ok\":false,\"error\":\"bad request\"}");
                return;
            }
            String method = parts[0];
            Uri uri = Uri.parse("http://x" + parts[1]);
            Map<String, String> headers = new HashMap<>();
            for (String h; (h = readLine(in)) != null && !h.isEmpty(); ) {
                int i = h.indexOf(':');
                if (i > 0) headers.put(h.substring(0, i).trim().toLowerCase(Locale.ROOT), h.substring(i + 1).trim());
            }
            int length = 0;
            try {
                length = Integer.parseInt(headers.getOrDefault("content-length", "0"));
            } catch (NumberFormatException e) {
                reply(out, 400, "{\"ok\":false,\"error\":\"bad length\"}");
                return;
            }
            if (length < 0 || length > MAX_BODY) {
                reply(out, 413, "{\"ok\":false,\"error\":\"too big\"}");
                return;
            }
            byte[] body = readBody(in, length);
            String path = uri.getPath() == null ? "" : uri.getPath();
            String key = headers.getOrDefault("x-flynnos-key", "");

            if ("POST".equals(method) && "/pair".equals(path)) {
                pair(out, body);
                return;
            }
            if (!keyMatches(key)) {
                reply(out, 403, "{\"ok\":false,\"error\":\"wrong key\"}");
                return;
            }
            if ("GET".equals(method) && "/ping".equals(path)) {
                reply(out, 200, "{\"ok\":true,\"front\":" + ScreenActivity.isFront() + "}");
                return;
            }
            if (!"POST".equals(method)) {
                reply(out, 405, "{\"ok\":false,\"error\":\"use POST\"}");
                return;
            }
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
                case "/show/pdf":
                case "/show/text":
                case "/show/web":
                    int page = 1;
                    try {
                        String p = uri.getQueryParameter("page");
                        if (p != null) page = Integer.parseInt(p);
                    } catch (NumberFormatException e) {
                        reply(out, 400, "{\"ok\":false,\"error\":\"bad page\"}");
                        return;
                    }
                    show(out, new Command(path.substring(6), body, page), t0);
                    return;
                default:
                    reply(out, 404, "{\"ok\":false,\"error\":\"unknown\"}");
            }
        } catch (IOException | InterruptedException e) {
            Log.w(TAG, "request failed: " + e.getClass().getSimpleName());
        }
    }

    private void show(OutputStream out, Command cmd, long t0) throws IOException, InterruptedException {
        ScreenActivity.submit(this, cmd);
        if (!cmd.await(20)) {
            reply(out, 504, "{\"ok\":false,\"error\":\"the screen did not draw in time\"}");
            return;
        }
        if (cmd.error() != null) {
            reply(out, 422, "{\"ok\":false,\"error\":" + quote(cmd.error()) + "}");
            return;
        }
        String pages = cmd.pages() > 0 ? ",\"pages\":" + cmd.pages() : "";
        reply(out, 200, "{\"ok\":true,\"drawn_ms\":" + cmd.drawnMs() + pages + ",\"total_ms\":" + ms(t0) + "}");
    }

    private void youtube(OutputStream out, String url, long t0) throws IOException {
        Uri u = Uri.parse(url);
        String host = u.getHost() == null ? "" : u.getHost();
        if (!"https".equals(u.getScheme()) || !(host.equals("www.youtube.com") || host.equals("youtube.com") || host.equals("youtu.be"))) {
            reply(out, 400, "{\"ok\":false,\"error\":\"not a YouTube link\"}");
            return;
        }
        Intent i = new Intent(Intent.ACTION_VIEW, u)
                .setClassName("com.amazon.firetv.youtube", "dev.cobalt.app.MainActivity")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            startActivity(i);
        } catch (RuntimeException e) {
            reply(out, 422, "{\"ok\":false,\"error\":\"YouTube app did not start\"}");
            return;
        }
        reply(out, 200, "{\"ok\":true,\"total_ms\":" + ms(t0) + "}");
    }

    private void pair(OutputStream out, byte[] body) throws IOException {
        if (SystemClock.elapsedRealtime() > pairUntil) {
            reply(out, 403, "{\"ok\":false,\"error\":\"pairing is closed\"}");
            return;
        }
        String key = new String(body, StandardCharsets.UTF_8).trim();
        if (!key.matches("[0-9a-f]{64}")) {
            reply(out, 400, "{\"ok\":false,\"error\":\"a key is 64 hex characters\"}");
            return;
        }
        File f = new File(getFilesDir(), "key");
        try (FileOutputStream o = new FileOutputStream(f)) {
            o.write(key.getBytes(StandardCharsets.UTF_8));
        }
        pairUntil = 0;
        Log.i(TAG, "paired");
        reply(out, 200, "{\"ok\":true}");
    }

    private boolean keyMatches(String given) {
        File f = new File(getFilesDir(), "key");
        if (!f.exists() || given.isEmpty()) return false;
        try {
            byte[] want = Files.readAllBytes(f.toPath());
            return MessageDigest.isEqual(want, given.getBytes(StandardCharsets.UTF_8));
        } catch (IOException e) {
            return false;
        }
    }

    private static long ms(long t0) {
        return (System.nanoTime() - t0) / 1_000_000;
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

    private static String readLine(InputStream in) throws IOException {
        ByteArrayOutputStream b = new ByteArrayOutputStream();
        for (int ch; (ch = in.read()) != -1; ) {
            if (ch == '\n') return b.toString("UTF-8").replace("\r", "");
            if (b.size() > 8192) throw new IOException("line too long");
            b.write(ch);
        }
        return b.size() == 0 ? null : b.toString("UTF-8");
    }

    private static byte[] readBody(InputStream in, int length) throws IOException {
        byte[] body = new byte[length];
        int off = 0;
        while (off < length) {
            int n = in.read(body, off, length - off);
            if (n < 0) throw new IOException("short body");
            off += n;
        }
        return body;
    }

    private static void reply(OutputStream out, int status, String json) throws IOException {
        byte[] b = json.getBytes(StandardCharsets.UTF_8);
        String head = "HTTP/1.1 " + status + " X\r\nContent-Type: application/json\r\nContent-Length: " + b.length
                + "\r\nConnection: close\r\n\r\n";
        out.write(head.getBytes(StandardCharsets.UTF_8));
        out.write(b);
        out.flush();
    }
}
