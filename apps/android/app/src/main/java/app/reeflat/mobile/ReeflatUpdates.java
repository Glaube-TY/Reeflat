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
import java.util.concurrent.atomic.AtomicReference;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.zip.ZipFile;

final class ReeflatUpdates {
    private static final String APK_TYPE = "application/vnd.android.package-archive";
    private final UpdateNetwork network;
    private final AtomicReference<HttpsURLConnection> active = new AtomicReference<>();
    private volatile JSONObject diagnostic;
    private volatile boolean closed;
    private Offer offer;
    private File verified;

    private record Offer(String version, String channel, int versionCode, long size, String sha256, String source, boolean preferProxy) {}
    private static final class SourceUnavailable extends IOException {}

    ReeflatUpdates(AndroidNetworkProxy system) {
        network = Mobile.newUpdateNetwork(system);
    }

    JSONObject diagnostic() {
        return diagnostic;
    }

    void close() {
        closed = true;
        network.close();
        HttpsURLConnection connection = active.getAndSet(null);
        if (connection != null) connection.disconnect();
    }

    JSObject check(Context context, String channel) throws Exception {
        offer = null;
        verified = null;
        if (!"stable".equals(channel) && !"preview".equals(channel)) throw new IOException();
        JSONObject checked = new JSONObject(network.check(context.getFilesDir().getCanonicalPath(), BuildConfig.VERSION_NAME, channel));
        diagnostic = checked.optJSONObject("diagnostic");
        JSObject result = new JSObject();
        result.put("diagnostic", diagnostic);
        result.put("installable", !BuildConfig.DEBUG);
        result.put("channel", channel);
        JSONObject payload = checked.optJSONObject("manifest");
        if (payload == null) {
            String stage = diagnostic.optString("stage");
            if ("stale".equals(stage)) result.put("state", "ahead");
            else if ("empty".equals(stage)) result.put("state", "empty");
            else result.put("unavailable", true);
            return result;
        }
        JSONObject reeflat = payload.getJSONObject("reeflat");
        if (reeflat.getInt("schema") != 2 || !channel.equals(reeflat.getString("channel"))) throw new IOException();
        JSONObject android = reeflat.getJSONObject("android");
        String version = payload.getString("version");
        if (!channel.equals(ReleaseUpdate.channel(version))) throw new IOException();
        int comparison = ReleaseUpdate.compareVersions(version, BuildConfig.VERSION_NAME);
        int versionCode = android.getInt("versionCode");
        if (!context.getPackageName().equals(android.getString("packageId"))
            || !"arm64-v8a".equals(android.getString("abi"))
            || android.getInt("minSdk") < 24 || android.getInt("minSdk") > Build.VERSION.SDK_INT
            || !Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a")
            || versionCode <= 0 || versionCode > 2100000000
            || comparison < 0 || (comparison == 0 && versionCode != BuildConfig.VERSION_CODE)) throw new IOException();
        if (comparison == 0) return result;
        String url = android.getString("url"), sha256 = android.getString("sha256");
        long size = android.getLong("size");
        if (versionCode <= BuildConfig.VERSION_CODE || !ReleaseUpdate.validAsset(version, url, size, sha256)) throw new IOException();
        String source = diagnostic.optString("source");
        if (!"github".equals(source) && !"r2".equals(source)) throw new IOException();
        offer = new Offer(version, channel, versionCode, size, sha256, source, "proxy".equals(diagnostic.optString("route")));
        result.put("version", version);
        return result;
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
                if (closed || source.equals(alternate)) throw failure;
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
        active.compareAndSet(connection, null);
        connection.disconnect();
    }

    private HttpsURLConnection connect(String source, String address, String proxy, int timeout) throws IOException {
        URI target = URI.create(address);
        for (int redirect = 0; redirect < 4; redirect++) {
            if (closed || Thread.currentThread().isInterrupted()) throw new IOException();
            HttpsURLConnection connection = (HttpsURLConnection) target.toURL().openConnection(AndroidNetworkProxy.connectionProxy(proxy));
            active.set(connection);
            if (closed) { disconnect(connection); throw new IOException(); }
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
