package com.flynnos.tv;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.Intent;
import android.view.View;
import android.webkit.WebSettings;

/**
 * Every call newer than Android 7.1 (API 25, Fire OS 6) lives here, and only
 * here: callers check {@code Build.VERSION.SDK_INT} first. The build's API
 * check compiles every other file against API 25, so a new call slipped in
 * anywhere else fails the build instead of crashing an old Fire TV.
 */
final class NewApi {
    private NewApi() {
    }

    /** API 26. */
    static void startForegroundService(Context ctx, Intent i) {
        ctx.startForegroundService(i);
    }

    /** API 26: a builder on a quiet channel of its own. */
    static Notification.Builder quietBuilder(Context ctx, String channel, String name) {
        ctx.getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(channel, name, NotificationManager.IMPORTANCE_MIN));
        return new Notification.Builder(ctx, channel);
    }

    /** API 26. */
    static void safeBrowsing(WebSettings s) {
        s.setSafeBrowsingEnabled(true);
    }

    /** API 29: runs {@code then} once the next frame has reached the screen. */
    static void afterFrameCommit(View v, Runnable then) {
        v.getViewTreeObserver().registerFrameCommitCallback(then);
        v.invalidate();
    }
}
