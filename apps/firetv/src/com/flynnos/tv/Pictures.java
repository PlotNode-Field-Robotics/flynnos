package com.flynnos.tv;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;

/** Decodes pictures on the request's own thread, never on the screen's. */
final class Pictures {
    private Pictures() {
    }

    /** The picture, shrunk in powers of two to about the screen; null if it is no picture. */
    static Bitmap decode(byte[] data, int[] screen) {
        BitmapFactory.Options o = new BitmapFactory.Options();
        o.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(data, 0, data.length, o);
        if (o.outWidth <= 0 || o.outHeight <= 0) return null;
        int sample = 1;
        while (o.outWidth / (sample * 2) >= screen[0] && o.outHeight / (sample * 2) >= screen[1]) sample *= 2;
        BitmapFactory.Options d = new BitmapFactory.Options();
        d.inSampleSize = sample;
        return BitmapFactory.decodeByteArray(data, 0, data.length, d);
    }
}
