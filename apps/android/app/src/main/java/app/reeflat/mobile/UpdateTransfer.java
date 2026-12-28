package app.reeflat.mobile;

import javax.net.ssl.HttpsURLConnection;
import java.io.EOFException;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.net.ConnectException;
import java.net.SocketTimeoutException;
import java.net.URI;
import java.net.UnknownHostException;
import java.security.MessageDigest;
import java.util.UUID;

final class UpdateTransfer {
    interface Connection {
        HttpsURLConnection open(URI target, String proxy) throws IOException;
    }

    interface Route {
        String resolve(String address, boolean preferProxy) throws Exception;
    }

    interface Observer {
        void progress(String source, long count);
        void verifying();
        void validate(File apk) throws Exception;
    }

    static final class InsufficientStorage extends IOException {
        private static final long serialVersionUID = 1L;
    }

    static final class SourceUnavailable extends IOException {
        private static final long serialVersionUID = 1L;
    }

    final String taskId = UUID.randomUUID().toString();
    private final Connection connection;
    private volatile HttpsURLConnection active;
    private volatile boolean cancelled;
    private boolean downloading = true;

    UpdateTransfer(Connection connection) {
        this.connection = connection;
    }

    boolean cancel(String task) {
        HttpsURLConnection current;
        synchronized (this) {
            if (!downloading || !taskId.equals(task)) return false;
            downloading = false;
            cancelled = true;
            current = active;
        }
        if (current != null) current.disconnect();
        return true;
    }

    synchronized boolean finish() {
        downloading = false;
        return cancelled;
    }

    private void check() throws InterruptedIOException {
        if (cancelled || Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
    }

    static void cleanup(File directory) {
        for (String name : new String[]{"reeflat.part", "reeflat-download.apk", "reeflat.apk"}) {
            File artifact = new File(directory, name);
            if (artifact.isFile()) artifact.delete();
        }
    }

    static void budget(long available, long size) throws InsufficientStorage {
        if (available < size * 2 + 32L * 1024 * 1024) throw new InsufficientStorage();
    }

    File download(File directory, ReleaseUpdate.Offer offer, Route route, Observer observer) throws Exception {
        if (!UpdatePolicy.installable()) throw new SecurityException("update_unavailable");
        if (!directory.isDirectory() && !directory.mkdir()) throw new IOException();
        cleanup(directory);
        budget(directory.getUsableSpace(), offer.size());
        File partial = new File(directory, "reeflat.part");
        File complete = new File(directory, "reeflat.apk");
        long started = System.nanoTime();
        String alternate = "r2".equals(offer.source()) ? "github" : "r2";
        for (String source : new String[]{offer.source(), alternate}) {
            check();
            if (source.equals(alternate)) observer.progress(source, 0);
            try {
                byte[] digest;
                try {
                    digest = receive(partial, offer, source, route, observer, started);
                } catch (SourceUnavailable | ConnectException | UnknownHostException | SocketTimeoutException | EOFException failure) {
                    check();
                    if (source.equals(alternate)) throw failure;
                    continue;
                }
                if (finish()) throw new InterruptedIOException();
                observer.verifying();
                if (partial.length() != offer.size() || !MessageDigest.isEqual(digest, ReleaseUpdate.digest(offer.sha256()))) throw new IOException();
                observer.validate(partial);
                if (!partial.renameTo(complete)) throw new IOException();
                return complete;
            } finally {
                if (active != null) {
                    active.disconnect();
                    active = null;
                }
                partial.delete();
            }
        }
        throw new IOException();
    }

    private byte[] receive(File partial, ReleaseUpdate.Offer offer, String source, Route route,
                           Observer observer, long started) throws Exception {
        String address = ReleaseUpdate.assetURL(source, offer.version(), offer.sha256());
        String proxy;
        try {
            proxy = route.resolve(address, source.equals(offer.source()) && offer.preferProxy());
        } catch (Exception failure) {
            if ("update_connection_unavailable".equals(failure.getMessage())) throw new SourceUnavailable();
            throw failure;
        }
        HttpsURLConnection response = connect(source, URI.create(address), proxy);
        long length = response.getContentLengthLong();
        if (length >= 0 && length != offer.size()) throw new IOException();
        long count = 0;
        long last = 0;
        long tick = started;
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        if (!partial.createNewFile()) throw new IOException();
        try (InputStream input = response.getInputStream(); FileOutputStream output = new FileOutputStream(partial)) {
            byte[] buffer = new byte[64 * 1024];
            while (true) {
                check();
                int received = input.read(buffer);
                check();
                if (received == -1) break;
                long now = System.nanoTime();
                if (now - started > 300_000_000_000L) throw new SocketTimeoutException();
                count += received;
                if (count > offer.size()) throw new IOException();
                output.write(buffer, 0, received);
                digest.update(buffer, 0, received);
                if (last == 0 || count - last >= 262144 || now - tick >= 180_000_000L || count == offer.size()) {
                    observer.progress(source, count);
                    last = count;
                    tick = now;
                }
            }
            output.getFD().sync();
        }
        if (count != offer.size()) throw new EOFException();
        return digest.digest();
    }

    static void verifyDigest(File apk, ReleaseUpdate.Offer offer) throws Exception {
        if (!apk.isFile() || apk.length() != offer.size()) throw new IOException();
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        long count = 0;
        try (InputStream input = new FileInputStream(apk)) {
            byte[] buffer = new byte[64 * 1024];
            for (int received; (received = input.read(buffer)) != -1;) {
                count += received;
                if (count > offer.size()) throw new IOException();
                digest.update(buffer, 0, received);
            }
        }
        if (count != offer.size() || !MessageDigest.isEqual(digest.digest(), ReleaseUpdate.digest(offer.sha256()))) throw new IOException();
    }

    private HttpsURLConnection connect(String source, URI target, String proxy) throws IOException {
        for (int redirect = 0; redirect < 4; redirect++) {
            check();
            HttpsURLConnection request = connection.open(target, proxy);
            active = request;
            check();
            request.setInstanceFollowRedirects(false);
            request.setConnectTimeout(20000);
            request.setReadTimeout(20000);
            request.setUseCaches(false);
            request.setRequestProperty("Accept-Encoding", "identity");
            int status = request.getResponseCode();
            if (status == 200) return request;
            if (status == 404 || status == 410 || (status >= 500 && status < 600)) throw new SourceUnavailable();
            String location = request.getHeaderField("Location");
            if (status < 300 || status >= 400 || location == null) throw new IOException();
            target = target.resolve(location);
            if (!"github".equals(source) || !ReleaseUpdate.validRedirect(target)) throw new IOException();
            request.disconnect();
            active = null;
        }
        throw new IOException();
    }
}
