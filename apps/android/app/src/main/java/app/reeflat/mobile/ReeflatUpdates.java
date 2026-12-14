package app.reeflat.mobile;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import androidx.core.content.FileProvider;
import app.reeflat.kernel.mobile.Mobile;
import app.reeflat.kernel.mobile.UpdateNetwork;
import com.getcapacitor.JSObject;
import org.json.JSONObject;

import javax.net.ssl.HttpsURLConnection;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.URI;
import java.net.SocketTimeoutException;
import java.net.ConnectException;
import java.net.UnknownHostException;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.zip.ZipFile;

final class ReeflatUpdates {
    private static final String APK_TYPE = "application/vnd.android.package-archive";
    private final UpdateNetwork network;
    private volatile JSONObject diagnostic;
    private static ReeflatUpdates instance;
    final java.util.concurrent.atomic.AtomicBoolean busy = new java.util.concurrent.atomic.AtomicBoolean();
    final java.util.concurrent.ExecutorService worker = java.util.concurrent.Executors.newSingleThreadExecutor();
    final Set<ReeflatPlugin> listeners = new java.util.concurrent.CopyOnWriteArraySet<>();
    final UpdateJournal journal;
    final UpdatePolicy policy = new UpdatePolicy();
    private final android.app.Application context;
    private ReleaseUpdate.Offer offer;
    private File verified;
    private long sequence;
    private volatile JSObject state;

    private static final class SourceUnavailable extends IOException {}

    private ReeflatUpdates(android.app.Application application) {
        context = application;
        network = Mobile.newUpdateNetwork(new AndroidNetworkProxy(application));
        journal = new UpdateJournal(new File(application.getNoBackupFilesDir(), "logs"), (source, destination) -> {
            try { android.system.Os.rename(source.getPath(), destination.getPath()); }
            catch (android.system.ErrnoException failure) { throw new IOException(failure); }
        });
    }

    static synchronized ReeflatUpdates shared(android.app.Application application) {
        if (instance == null) instance = new ReeflatUpdates(application);
        return instance;
    }

    JSONObject diagnostic() {
        return diagnostic;
    }

    private JSONObject preferences(String action, JSONObject input) throws Exception {
        return new JSONObject(Mobile.applicationUpdatePreferences(context.getFilesDir().getCanonicalPath(), action, input.toString()));
    }

    private JSObject publish(String phase, JSONObject prefs, String code) {
        return publish(phase, prefs, code, null, 0);
    }

    private JSObject publish(String phase, JSONObject prefs, String code, String event, long started) {
        JSObject next = new JSObject();
        next.put("sequence", ++sequence);
        next.put("phase", phase);
        next.put("taskId", state == null || "checking".equals(phase) || "idle".equals(phase)
            ? java.util.UUID.randomUUID().toString() : state.optString("taskId"));
        next.put("preferences", prefs);
        next.put("channel", prefs.optString("channel"));
        next.put("edition", BuildConfig.DEBUG ? "debug" : "release");
        if (diagnostic != null) next.put("diagnostic", diagnostic);
        if (code != null && !code.isEmpty()) next.put("code", code);
        if (offer != null) {
            JSObject candidate = new JSObject();
            candidate.put("version", offer.version());
            candidate.put("size", offer.size());
            candidate.put("channel", offer.channel());
            candidate.put("source", offer.source());
            candidate.put("notes", offer.notes());
            candidate.put("pubDate", offer.pubDate());
            candidate.put("installable", !BuildConfig.DEBUG);
            next.put("offer", candidate);
        }
        if (event != null) journal.finish(event, BuildConfig.VERSION_NAME, next, android.os.SystemClock.elapsedRealtime() - started);
        state = next;
        for (ReeflatPlugin plugin : listeners) plugin.updateChanged(next);
        return next;
    }

    synchronized JSObject snapshot() throws Exception {
        if (state == null) publish("idle", preferences("read", new JSONObject()), null);
        return state;
    }

    JSObject configure(JSONObject input) throws Exception {
        JSONObject prefs = preferences("configure", input);
        if (state == null || !prefs.optString("channel").equals(state.optString("channel"))) {
            offer = null;
            verified = null;
            return publish("idle", prefs, null);
        }
        return publish(state.optString("phase"), prefs, state.optString("code"));
    }

    private String check(String channel) throws Exception {
        diagnostic = null;
        JSONObject checked = new JSONObject(network.check(context.getFilesDir().getCanonicalPath(), BuildConfig.VERSION_NAME, channel));
        diagnostic = checked.optJSONObject("diagnostic");
        JSONObject payload = checked.optJSONObject("manifest");
        if (payload == null) {
            return switch (diagnostic.optString("stage")) {
                case "stale" -> "ahead";
                case "empty" -> "empty";
                default -> "unavailable";
            };
        }
        offer = ReleaseUpdate.parse(payload, diagnostic, channel, context.getPackageName(), BuildConfig.VERSION_NAME,
            BuildConfig.VERSION_CODE, Build.VERSION.SDK_INT, Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a"));
        return offer == null ? "current" : "available";
    }

    JSObject run(String action, String taskId, String version, ReeflatPlugin plugin) throws Exception {
        JSONObject prefs = snapshot().getJSONObject("preferences");
        String channel = prefs.getString("channel");
        boolean automatic = "auto".equals(action);
        boolean checking = automatic || "check".equals(action);
        long start = android.os.SystemClock.elapsedRealtime();
        String phase;
        String code = null;
        if (checking) {
            if (automatic && (!plugin.updateForeground() || "ready".equals(state.optString("phase")) || !policy.due(prefs, System.currentTimeMillis()))) return state;
            policy.start();
            offer = null;
            verified = null;
            publish("checking", prefs, null);
            try { phase = check(channel); }
            catch (Exception failure) { phase = "unavailable"; }
            boolean failed = "unavailable".equals(phase);
            if (failed) code = "update_unavailable";
            if (!failed || automatic) {
                try {
                    prefs = preferences("record", new JSONObject().put("channel", channel).put("failures", policy.record(channel, failed)));
                } catch (Exception failure) { code = "update_unavailable"; }
            }
        } else {
            if (BuildConfig.DEBUG || !matchesOffer(channel, version) || !taskId.equals(state.optString("taskId"))) throw new IOException();
            if ("download".equals(action) && ("available".equals(state.optString("phase")) || "failed".equals(state.optString("phase")))) {
                publish("downloading", prefs, null);
                try {
                    download(context, channel, version);
                    phase = "ready";
                } catch (Exception failure) {
                    phase = "failed";
                    code = "update_download_failed";
                }
            } else if ("install".equals(action) && "ready".equals(state.optString("phase"))) {
                publish("installing", prefs, null);
                try {
                    boolean permission = plugin.startInstaller(channel, version);
                    phase = permission ? "ready" : "handoff";
                    if (permission) code = "permission";
                } catch (Exception failure) {
                    phase = "ready";
                    code = "update_unavailable";
                }
            } else throw new IOException();
        }
        return publish(phase, prefs, code, checking ? "check" : action, start);
    }

    private boolean matchesOffer(String channel, String version) {
        return offer != null && offer.channel().equals(channel) && offer.version().equals(version);
    }

    void download(Context context, String channel, String version) throws Exception {
        if (BuildConfig.DEBUG || !matchesOffer(channel, version)) throw new IOException();
        verified = null;
        File directory = new File(context.getCacheDir(), "updates");
        if (!directory.isDirectory() && !directory.mkdir()) throw new IOException();
        File partial = new File(directory, "reeflat-download.apk");
        File complete = new File(directory, "reeflat.apk");
        long started = android.os.SystemClock.elapsedRealtime();
        String alternate = "r2".equals(offer.source()) ? "github" : "r2";
        for (String source : new String[]{offer.source(), alternate}) {
            try {
                downloadFrom(context, partial, complete, source, started);
                return;
            } catch (SourceUnavailable | ConnectException | UnknownHostException | SocketTimeoutException failure) {
                if (source.equals(alternate)) throw failure;
            }
        }
        throw new IOException();
    }

    private void downloadFrom(Context context, File partial, File complete, String source, long started) throws Exception {
        String address = ReleaseUpdate.assetURL(source, offer.version());
        String proxy;
        try {
            proxy = network.downloadProxy(context.getFilesDir().getCanonicalPath(), address,
                source.equals(offer.source()) && offer.preferProxy());
        } catch (Exception failure) {
            if ("update_connection_unavailable".equals(failure.getMessage())) throw new SourceUnavailable();
            throw failure;
        }
        HttpsURLConnection connection = connect(source, address, proxy, 20000);
        try {
            long count = 0;
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            try (InputStream input = connection.getInputStream(); FileOutputStream output = new FileOutputStream(partial)) {
                byte[] buffer = new byte[64 * 1024];
                for (int received; (received = input.read(buffer)) != -1;) {
                    count += received;
                    if (count > offer.size() || android.os.SystemClock.elapsedRealtime() - started > 300000) throw new IOException();
                    output.write(buffer, 0, received);
                    digest.update(buffer, 0, received);
                }
            }
            if (count != offer.size() || !MessageDigest.isEqual(digest.digest(), ReleaseUpdate.digest(offer.sha256()))) throw new IOException();
            validatePackage(context, partial);
            if (!partial.renameTo(complete)) throw new IOException();
            verified = complete;
        } finally {
            disconnect(connection);
            partial.delete();
        }
    }

    Intent installation(Activity activity, String channel, String version) throws Exception {
        if (BuildConfig.DEBUG || !matchesOffer(channel, version) || verified == null || !verified.isFile() || verified.length() != offer.size()) throw new IOException();
        validatePackage(activity, verified);
        if (Build.VERSION.SDK_INT >= 26 && !activity.getPackageManager().canRequestPackageInstalls()) {
            return new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.getPackageName()));
        }
        Uri uri = FileProvider.getUriForFile(activity, activity.getPackageName() + ".updates", verified);
        Intent installer = new Intent(Intent.ACTION_VIEW).setDataAndType(uri, APK_TYPE).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        ResolveInfo target = activity.getPackageManager().resolveActivity(installer, PackageManager.MATCH_SYSTEM_ONLY | PackageManager.MATCH_DEFAULT_ONLY);
        if (target == null) throw new IOException();
        return installer.setClassName(target.activityInfo.packageName, target.activityInfo.name);
    }

    private void validatePackage(Context context, File apk) throws Exception {
        PackageManager packages = context.getPackageManager();
        int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
        PackageInfo current = packages.getPackageInfo(context.getPackageName(), flags);
        PackageInfo archive = packages.getPackageArchiveInfo(apk.getPath(), flags);
        if (archive == null || !current.packageName.equals(archive.packageName)
            || !offer.version().equals(archive.versionName)
            || versionCode(archive) <= versionCode(current) || versionCode(archive) != offer.versionCode()
            || (archive.applicationInfo.flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
            || !signatures(current).equals(signatures(archive))) throw new IOException();
        try (ZipFile contents = new ZipFile(apk)) {
            if (contents.getEntry("lib/arm64-v8a/libgojni.so") == null) throw new IOException();
            var entries = contents.entries();
            while (entries.hasMoreElements()) {
                String name = entries.nextElement().getName();
                if (name.startsWith("lib/") && name.endsWith(".so") && !name.startsWith("lib/arm64-v8a/")) throw new IOException();
            }
        }
    }

    private static long versionCode(PackageInfo info) {
        return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
    }

    private static Set<Signature> signatures(PackageInfo info) throws IOException {
        Signature[] signers = Build.VERSION.SDK_INT >= 28
            ? (info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners()) : info.signatures;
        if (signers == null || signers.length == 0) throw new IOException();
        return new HashSet<>(Arrays.asList(signers));
    }

    private void disconnect(HttpsURLConnection connection) {
        connection.disconnect();
    }

    private HttpsURLConnection connect(String source, String address, String proxy, int timeout) throws IOException {
        URI target = URI.create(address);
        for (int redirect = 0; redirect < 4; redirect++) {
            if (Thread.currentThread().isInterrupted()) throw new IOException();
            HttpsURLConnection connection = (HttpsURLConnection) target.toURL().openConnection(AndroidNetworkProxy.connectionProxy(proxy));
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(timeout);
            connection.setReadTimeout(timeout);
            connection.setUseCaches(false);
            try {
                int status = connection.getResponseCode();
                if (status == 200) return connection;
                if (status == 404 || status == 410 || (status >= 500 && status < 600)) throw new SourceUnavailable();
                String location = connection.getHeaderField("Location");
                if (status < 300 || status >= 400 || location == null) throw new IOException();
                target = target.resolve(location);
                if (!"github".equals(source) || !ReleaseUpdate.validRedirect(target)) throw new IOException();
            } catch (IOException | RuntimeException error) {
                disconnect(connection);
                throw error;
            }
            disconnect(connection);
        }
        throw new IOException();
    }
}
