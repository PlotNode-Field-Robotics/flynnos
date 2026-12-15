package com.flynnos.tv;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;

import java.io.IOException;
import java.math.BigInteger;
import java.security.GeneralSecurityException;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.cert.Certificate;
import java.security.spec.ECGenParameterSpec;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;

import javax.net.ssl.KeyManagerFactory;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLServerSocket;
import javax.security.auth.x500.X500Principal;

/**
 * The screen's TLS identity: an EC key made once inside Android's keystore,
 * where it never leaves, with a self-signed certificate. FlynnOS does not
 * trust it by name: it pins the certificate's SHA-256, which the app writes to
 * the device log when pairing opens, and only ADB (the owner's side) reads it.
 */
final class Tls {
    private static final String ALIAS = "flynnos-screen";
    private static final long YEAR_MS = 365L * 24 * 3600 * 1000;

    private Tls() {
    }

    /** Made once; synchronized so the listener and pairing never both make the key at the same time. */
    private static synchronized KeyStore store() throws GeneralSecurityException, IOException {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        // A key without its certificate (an interrupted first start) is made again.
        if (ks.containsAlias(ALIAS) && ks.getCertificate(ALIAS) == null) ks.deleteEntry(ALIAS);
        if (!ks.containsAlias(ALIAS)) {
            KeyPairGenerator g = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore");
            long now = System.currentTimeMillis();
            g.initialize(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                    .setAlgorithmParameterSpec(new ECGenParameterSpec("secp256r1"))
                    .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256,
                            KeyProperties.DIGEST_SHA384, KeyProperties.DIGEST_SHA512)
                    .setCertificateSubject(new X500Principal("CN=FlynnOS screen"))
                    .setCertificateSerialNumber(BigInteger.valueOf(now))
                    .setCertificateNotBefore(new Date(now - YEAR_MS))
                    .setCertificateNotAfter(new Date(now + 30 * YEAR_MS))
                    .build());
            g.generateKeyPair();
        }
        return ks;
    }

    /** A TLS listener, not yet bound, that offers TLS 1.2 and newer only. */
    static SSLServerSocket serverSocket() throws GeneralSecurityException, IOException {
        KeyManagerFactory kmf = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm());
        kmf.init(store(), null);
        SSLContext c = SSLContext.getInstance("TLS");
        c.init(kmf.getKeyManagers(), null, null);
        SSLServerSocket s = (SSLServerSocket) c.getServerSocketFactory().createServerSocket();
        List<String> keep = new ArrayList<>();
        for (String p : s.getSupportedProtocols()) {
            if (p.equals("TLSv1.2") || p.equals("TLSv1.3")) keep.add(p);
        }
        s.setEnabledProtocols(keep.toArray(new String[0]));
        return s;
    }

    /** The certificate's SHA-256 in lower-case hex, or null if there is none yet. */
    static String fingerprint() {
        try {
            Certificate cert = store().getCertificate(ALIAS);
            if (cert == null) return null;
            byte[] d = MessageDigest.getInstance("SHA-256").digest(cert.getEncoded());
            StringBuilder b = new StringBuilder();
            for (byte x : d) b.append(String.format(Locale.ROOT, "%02x", x));
            return b.toString();
        } catch (GeneralSecurityException | IOException e) {
            return null;
        }
    }
}
