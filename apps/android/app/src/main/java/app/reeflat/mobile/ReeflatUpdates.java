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
import com.getcapacitor.JSObject;
import org.json.JSONObject;

import javax.net.ssl.HttpsURLConnection;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.zip.ZipFile;

final class ReeflatUpdates {
    private static final String APK_TYPE = "application/vnd.android.package-archive";
    private Offer offer;
    private File verified;

    private record Offer(String version, int versionCode, String url, long size, String sha256) {}

    JSObject check(Context context) throws Exception {
        offer = null;
        verified = null;
        HttpsURLConnection connection = connect(ReleaseUpdate.FEED, 10000);
        JSONObject payload;
        try (InputStream input = connection.getInputStream(); ByteArrayOutputStream body = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[4096];
            for (int received; (received = input.read(buffer)) != -1;) {
                if (body.size() + received > 64 * 1024) throw new IOException();
                body.write(buffer, 0, received);
            }
            payload = new JSONObject(new String(body.toByteArray(), StandardCharsets.UTF_8));
        } finally {
            connection.disconnect();
        }
        JSONObject reeflat = payload.getJSONObject("reeflat");
        if (reeflat.getInt("schema") != 1 || !"preview".equals(reeflat.getString("channel"))) throw new IOException();
        JSONObject android = reeflat.getJSONObject("android");
        String version = payload.getString("version");
        int comparison = ReleaseUpdate.compareVersions(version, BuildConfig.VERSION_NAME);
        int versionCode = android.getInt("versionCode");
        if (!context.getPackageName().equals(android.getString("packageId"))
            || !"arm64-v8a".equals(android.getString("abi"))
            || android.getInt("minSdk") < 24 || android.getInt("minSdk") > Build.VERSION.SDK_INT
            || !Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a")
            || versionCode <= 0 || versionCode > 2100000000
            || comparison < 0 || (comparison == 0 && versionCode != BuildConfig.VERSION_CODE)) throw new IOException();
        JSObject result = new JSObject();
        result.put("installable", !BuildConfig.DEBUG);
        if (comparison == 0) return result;
        String url = android.getString("url"), sha256 = android.getString("sha256");
        long size = android.getLong("size");
        if (versionCode <= BuildConfig.VERSION_CODE || !ReleaseUpdate.validAsset(version, url, size, sha256)) throw new IOException();
        offer = new Offer(version, versionCode, url, size, sha256);
        result.put("version", version);
        return result;
    }

    void download(Context context) throws Exception {
        if (BuildConfig.DEBUG || offer == null) throw new IOException();
        verified = null;
        File directory = new File(context.getCacheDir(), "updates");
        if (!directory.isDirectory() && !directory.mkdir()) throw new IOException();
        File partial = new File(directory, "reeflat-download.apk");
        File complete = new File(directory, "reeflat.apk");
        HttpsURLConnection connection = connect(offer.url(), 20000);
        try {
            long count = 0;
            long started = android.os.SystemClock.elapsedRealtime();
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
            connection.disconnect();
            partial.delete();
        }
    }

    Intent installation(Activity activity) throws Exception {
        if (BuildConfig.DEBUG || offer == null || verified == null || !verified.isFile() || verified.length() != offer.size()) throw new IOException();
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

    private static HttpsURLConnection connect(String address, int timeout) throws IOException {
        URI target = URI.create(address);
        for (int redirect = 0; redirect < 4; redirect++) {
            HttpsURLConnection connection = (HttpsURLConnection) target.toURL().openConnection();
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(timeout);
            connection.setReadTimeout(timeout);
            connection.setUseCaches(false);
            try {
                int status = connection.getResponseCode();
                if (status == 200) return connection;
                String location = connection.getHeaderField("Location");
                if (status < 300 || status >= 400 || location == null) throw new IOException();
                target = target.resolve(location);
                if (!ReleaseUpdate.validRedirect(target)) throw new IOException();
            } catch (IOException | RuntimeException error) {
                connection.disconnect();
                throw error;
            }
            connection.disconnect();
        }
        throw new IOException();
    }
}
