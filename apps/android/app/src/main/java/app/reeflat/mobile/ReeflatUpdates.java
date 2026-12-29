package app.reeflat.mobile;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import androidx.core.content.FileProvider;
import org.json.JSONObject;

import javax.net.ssl.HttpsURLConnection;
import java.io.File;
import java.io.IOException;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.zip.ZipFile;

final class ReeflatUpdates {
    private static final String APK_TYPE = "application/vnd.android.package-archive";
    private final AndroidNetworkProxy network;
    private volatile JSONObject diagnostic;
    private static ReeflatUpdates instance;
    final java.util.concurrent.atomic.AtomicBoolean busy = new java.util.concurrent.atomic.AtomicBoolean();
    final java.util.concurrent.ExecutorService worker = java.util.concurrent.Executors.newSingleThreadExecutor();
    final UpdateJournal journal;
    final UpdatePolicy policy = new UpdatePolicy();
    private final android.app.Application context;
    private ReleaseUpdate.Offer offer;
    private File verified;
    private String envelope;
    private String protection;
    private void recheck() throws IOException {
        if (envelope == null || MainActivity.updateControl("validate-" + offer.channel(), envelope) == null) throw new IOException();
    }
    private long sequence;
    private volatile JSONObject state;

    private final File directory;
    private volatile UpdateTransfer transfer;
    private long receivedBytes;
    private String downloadSource;

    private ReeflatUpdates(android.app.Application application) {
        context = application;
        directory = new File(application.getCacheDir(), "updates");
        worker.execute(() -> UpdateTransfer.cleanup(directory));
        network = new AndroidNetworkProxy(application);
        journal = new UpdateJournal(new File(application.getNoBackupFilesDir(), "logs"), (source, destination) -> {
            try { android.system.Os.rename(source.getPath(), destination.getPath()); }
            catch (android.system.ErrnoException failure) { throw new IOException(failure); }
        });
        readBoot();
    }

    void readBoot() {
        journal.readBoot(BuildConfig.VERSION_NAME, BuildConfig.DEBUG ? "debug" : "release", System.currentTimeMillis());
    }

    static synchronized ReeflatUpdates shared(android.app.Application application) {
        if (instance == null) instance = new ReeflatUpdates(application);
        return instance;
    }

    JSONObject diagnostic() {
        return diagnostic;
    }

    private JSONObject preferences(String action, JSONObject input) throws Exception {
        String prefs=MainActivity.updateControl(action,input.toString());
        if (prefs==null) throw new IOException();
        return new JSONObject(prefs);
    }

    private JSONObject publish(String phase, JSONObject prefs, String code) {
        return publish(phase, prefs, code, null, 0);
    }

    private JSONObject publish(String phase, JSONObject prefs, String code, String event, long started) {
        try {
        JSONObject next = new JSONObject();
        next.put("sequence", ++sequence);
        next.put("bootPending", journal.bootPending());
        next.put("snapshotProtection", protection);
        if (journal.notice() != null) next.put("postUpdate", journal.notice());
        next.put("phase", phase);
        if ("downloading".equals(phase)) {
            next.put("progress", new JSONObject().put("receivedBytes", receivedBytes).put("totalBytes", offer.size()));
        }
        next.put("taskId", transfer != null ? transfer.taskId : state == null || "checking".equals(phase) || "idle".equals(phase)
            ? java.util.UUID.randomUUID().toString() : state.optString("taskId"));
        next.put("preferences", prefs);
        next.put("channel", prefs.optString("channel"));
        next.put("edition", BuildConfig.DEBUG ? "debug" : "release");
        if (diagnostic != null) next.put("diagnostic", diagnostic);
        if (code != null && !code.isEmpty()) next.put("code", code);
        if (offer != null) {
            JSONObject candidate = new JSONObject();
            candidate.put("version", offer.version());
            candidate.put("size", offer.size());
            candidate.put("channel", offer.channel());
            candidate.put("source", downloadSource == null ? offer.source() : downloadSource);
            candidate.put("notes", offer.notes());
            candidate.put("pubDate", offer.pubDate());
            candidate.put("installable", !BuildConfig.DEBUG);
            next.put("offer", candidate);
        }
        if (event != null) journal.finish(event, BuildConfig.VERSION_NAME, next, android.os.SystemClock.elapsedRealtime() - started);
        state = next;
        return next;
        } catch (org.json.JSONException invalid) { throw new IllegalStateException(invalid); }
    }

    synchronized JSONObject snapshot() throws Exception {
        if (state == null) publish("idle", preferences("read", new JSONObject()), null);
        JSONObject current = state;
        if ("permission".equals(current.optString("code")) && context.getPackageManager().canRequestPackageInstalls()) {
            JSONObject ready = new JSONObject(current.toString());
            ready.remove("code");
            return ready;
        }
        return current;
    }

    private boolean locked() {
        return state != null && ("restart_required".equals(state.optString("phase")) || "handoff".equals(state.optString("phase")));
    }

    void returned(MainActivity plugin) {
        if (state == null || !"handoff".equals(state.optString("phase"))) return;
        boolean restored = plugin.restoreHost();
        if (restored) readBoot();
        publish(restored ? "ready" : "restart_required", state.optJSONObject("preferences"), restored ? null : "update_shutdown_failed");
    }

    boolean sameVersion() {
        try {
            PackageInfo installed = context.getPackageManager().getPackageInfo(context.getPackageName(), 0);
            return BuildConfig.VERSION_NAME.equals(installed.versionName) && versionCode(installed) == BuildConfig.VERSION_CODE;
        } catch (Exception failure) {
            return false;
        }
    }

    JSONObject configure(JSONObject input) throws Exception {
        if (locked()) return state;
        JSONObject prefs = preferences("configure", input);
        if (state == null || !prefs.optString("channel").equals(state.optString("channel"))) {
            offer = null;
            clearCandidate();
            return publish("idle", prefs, null);
        }
        return publish(state.optString("phase"), prefs, state.optString("code"));
    }

    private String updateProxy(String url) {
        return "auto".equals(MainActivity.updateControl("proxy","")) ? network.resolveProxy(url) : "";
    }

    private String check(String channel) throws Exception {
        if (!"stable".equals(channel) && !"preview".equals(channel)) throw new IOException();
        if (!"true".equals(MainActivity.updateControl("configured",""))) return "unavailable";
        String mirror = "https://dl.reeflat.cn/updates/" + channel + "/latest.json";
        String[] feeds = "stable".equals(channel) ? new String[]{mirror, ReleaseUpdate.RELEASES + "/latest/download/latest.json"} : new String[]{mirror};
        long started = android.os.SystemClock.elapsedRealtime();
        for (String feed : feeds) {
            String proxy = updateProxy(feed);
            for (String route : proxy.isEmpty() ? new String[]{""} : new String[]{proxy, ""}) {
                JSONObject attempt = new JSONObject().put("purpose","update").put("channel",channel)
                    .put("source",feed.equals(mirror) ? "r2" : "github").put("route",route.isEmpty() ? "direct" : "proxy");
                try {
                    String raw = manifest(feed, route);
                    String result = MainActivity.updateControl("validate-" + channel, raw);
                    if (result == null || !Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a")) throw new IOException();
                    JSONObject android = new JSONObject(result);
                    envelope = raw;
                    offer = ReleaseUpdate.verified(android, attempt);
                    attempt.put("stage","ok");
                    return android.getString("phase");
                } catch (UpdateTransfer.SourceUnavailable | java.net.ConnectException | java.net.UnknownHostException | java.net.SocketTimeoutException | java.io.EOFException failure) {
                    attempt.put("stage","response");
                } catch (Exception failure) {
                    attempt.put("stage","trust");
                    throw failure;
                } finally {
                    diagnostic = attempt.put("elapsedMs",android.os.SystemClock.elapsedRealtime()-started);
                }
            }
        }
        return "unavailable";
    }

    private String manifest(String feed, String proxy) throws Exception {
        java.net.URI address = java.net.URI.create(feed);
        for (int hops=0;hops<=4;hops++) {
            HttpsURLConnection response = (HttpsURLConnection) address.toURL().openConnection(AndroidNetworkProxy.connectionProxy(proxy));
            response.setInstanceFollowRedirects(false);
            response.setUseCaches(false);
            response.setConnectTimeout(8000);
            response.setReadTimeout(10000);
            try {
                int code = response.getResponseCode();
                if (code>=300 && code<400 && feed.startsWith(ReleaseUpdate.RELEASES + "/")) {
                    address = address.resolve(response.getHeaderField("Location"));
                    if (!ReleaseUpdate.validRedirect(address) && !(hops==0 && address.toString().matches(java.util.regex.Pattern.quote(ReleaseUpdate.RELEASES)+"/download/v[0-9.]+/latest[.]json"))) throw new IOException();
                    continue;
                }
                if (code == 404 || code == 410 || code >= 500 && code < 600) throw new UpdateTransfer.SourceUnavailable();
                if (code!=200 || response.getContentLengthLong()>65536) throw new IOException();
                try (var stream=response.getInputStream();var content=new java.io.ByteArrayOutputStream()) {
                    byte[] chunk=new byte[4096];
                    for(int count;(count=stream.read(chunk))!=-1;){
                        if(content.size()+count>65536) throw new IOException();
                        content.write(chunk,0,count);
                    }
                    return java.nio.charset.StandardCharsets.UTF_8.newDecoder().decode(java.nio.ByteBuffer.wrap(content.toByteArray())).toString();
                }
            } finally {
                response.disconnect();
            }
        }
        throw new IOException();
    }

    JSONObject run(String action, String taskId, String version, MainActivity plugin) throws Exception {
        if (locked()) return state;
        JSONObject prefs = snapshot().getJSONObject("preferences");
        String channel = prefs.getString("channel");
        if ("reportBoot".equals(action)) {
            String outcome = plugin.confirmUpdate();
            if (outcome.isEmpty()) return state;
            JSONObject confirmation = new JSONObject(outcome);
            protection = confirmation.getString("protection");
            journal.finishBoot(BuildConfig.VERSION_NAME, BuildConfig.DEBUG ? "debug" : "release", confirmation.getString("outcome"), System.currentTimeMillis());
            return publish(state.getString("phase"), prefs, state.optString("code", ""));
        }
        boolean automatic = "auto".equals(action);
        boolean checking = automatic || "check".equals(action);
        long start = android.os.SystemClock.elapsedRealtime();
        String phase;
        String code = null;
        if (checking) {
            if (automatic && (!plugin.updateForeground() || "ready".equals(state.optString("phase")) || !policy.due(prefs, System.currentTimeMillis()))) return state;
            policy.start();
            offer = null;
            clearCandidate();
            publish("checking", prefs, null);
            try { phase = check(channel); }
            catch (Exception failure) { phase = "unavailable"; }
            boolean failed = "unavailable".equals(phase);
            if (failed) code = diagnostic != null && "upgrade_required".equals(diagnostic.optString("stage")) ? "upgrade_required" : "update_unavailable";
            if (!failed || automatic) {
                try {
                    prefs = preferences("record", new JSONObject().put("channel", channel).put("failures", policy.record(channel, failed)));
                } catch (Exception failure) { code = "update_unavailable"; }
            }
        } else {
            if (!UpdatePolicy.installable() || !matchesOffer(channel, version) || !taskId.equals(state.optString("taskId"))) throw new IOException();
            if ("download".equals(action) && ("available".equals(state.optString("phase")) || "failed".equals(state.optString("phase")) || "cancelled".equals(state.optString("phase")))) {
                UpdateTransfer current = new UpdateTransfer((target, proxy) ->
                    (HttpsURLConnection) target.toURL().openConnection(AndroidNetworkProxy.connectionProxy(proxy)));
                verified = null;
                transfer = current;
                try {
                    download(current, prefs);
                    phase = "ready";
                } catch (Exception failure) {
                    if (current.finish()) {
                        phase = "cancelled";
                        code = "cancelled";
                    } else {
                        phase = "failed";
                        code = failure instanceof UpdateTransfer.InsufficientStorage ? "insufficient_storage" : "update_download_failed";
                    }
                } finally {
                    current.finish();
                    transfer = null;
                }
            } else if (("install".equals(action) || "preflight".equals(action)) && "ready".equals(state.optString("phase"))) {
                boolean preflight = "preflight".equals(action);
                if (!preflight) publish("installing", prefs, null);
                try {
                    code = plugin.startInstaller(channel, version, preflight);
                    phase = "update_shutdown_failed".equals(code) ? "restart_required" : preflight || !code.isEmpty() ? "ready" : "handoff";
                    if (preflight) return publish(phase, prefs, code);
                } catch (Exception failure) {
                    phase = verified == null ? "failed" : "ready";
                    code = verified == null ? "update_download_failed" : "update_installer_failed";
                    if (preflight) return publish(phase, prefs, code);
                }
            } else throw new IOException();
        }
        return publish(phase, prefs, code, checking ? "check" : action, start);
    }

    private boolean matchesOffer(String channel, String version) {
        return offer != null && offer.channel().equals(channel) && offer.version().equals(version);
    }

    private void clearCandidate() {
        verified = null;
        downloadSource = null;
        UpdateTransfer.cleanup(directory);
    }

    boolean cancel(String taskId) {
        UpdateTransfer current = transfer;
        return current != null && current.cancel(taskId);
    }

    private void download(UpdateTransfer current, JSONObject prefs) throws Exception {
        if (!UpdatePolicy.installable()) throw new IOException();
        recheck();
        UpdateTransfer.Observer observer = new UpdateTransfer.Observer() {
            public void progress(String source, long count) {
                receivedBytes = count;
                downloadSource = source;
                publish("downloading", prefs, null);
            }

            public void verifying() {
                publish("verifying", prefs, null);
            }

            public void validate(File apk) throws Exception {
                validatePackage(context, apk);
            }
        };
        observer.progress(offer.source(), 0);
        verified = current.download(directory, offer,
            (address, preferProxy) -> preferProxy ? updateProxy(address) : "", observer);
    }

    Intent installation(Activity activity, String channel, String version) throws Exception {
        if (!UpdatePolicy.installable() || !matchesOffer(channel, version) || verified == null) throw new IOException();
        try {
            recheck();
            UpdateTransfer.verifyDigest(verified, offer);
            validatePackage(activity, verified);
        } catch (Exception failure) {
            clearCandidate();
            throw failure;
        }
        if (!activity.getPackageManager().canRequestPackageInstalls()) {
            return new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + activity.getPackageName()));
        }
        Uri uri = FileProvider.getUriForFile(activity, activity.getPackageName() + ".updates", verified);
        Intent installer = new Intent(Intent.ACTION_VIEW).setDataAndType(uri, APK_TYPE).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        PackageManager packages = activity.getPackageManager();
        ResolveInfo preferred = packages.resolveActivity(installer, PackageManager.MATCH_SYSTEM_ONLY | PackageManager.MATCH_DEFAULT_ONLY);
        var candidates = new HashSet<Installer>();
        for (ResolveInfo match : packages.queryIntentActivities(installer, PackageManager.MATCH_SYSTEM_ONLY)) {
            var info = match.activityInfo;
            if (info == null || info.applicationInfo == null || !info.exported || !info.enabled || !info.applicationInfo.enabled) continue;
            Installer candidate = new Installer(info.packageName, info.name);
            if (candidate.trusted(info.applicationInfo.flags, packages.checkPermission(android.Manifest.permission.INSTALL_PACKAGES, info.packageName))) {
                candidates.add(candidate);
            }
        }
        Installer target = Installer.choose(candidates, preferred == null || preferred.activityInfo == null ? null
            : new Installer(preferred.activityInfo.packageName, preferred.activityInfo.name));
        return target == null ? null : installer.setClassName(target.packageName(), target.activityName());
    }

    record Installer(String packageName, String activityName) {
        boolean trusted(int flags, int permission) {
            return (flags & (ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP)) != 0
                && permission == PackageManager.PERMISSION_GRANTED && !"android".equals(packageName)
                && !activityName.endsWith("ResolverActivity") && !activityName.endsWith("ChooserActivity");
        }

        static Installer choose(Set<Installer> trusted, Installer preferred) {
            if (preferred != null && trusted.contains(preferred)) return preferred;
            return trusted.size() == 1 ? trusted.iterator().next() : null;
        }
    }

    private void validatePackage(Context context, File apk) throws Exception {
        PackageManager packages = context.getPackageManager();
        int flags = Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
        PackageInfo current = packages.getPackageInfo(context.getPackageName(), flags);
        PackageInfo archive = packages.getPackageArchiveInfo(apk.getPath(), flags);
        if (archive == null || archive.applicationInfo == null || archive.applicationInfo.minSdkVersion != 26 || !current.packageName.equals(archive.packageName)
            || !offer.version().equals(archive.versionName)
            || versionCode(archive) <= versionCode(current) || versionCode(archive) != offer.versionCode()
            || (archive.applicationInfo.flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
            || !signatures(current).equals(signatures(archive))) throw new IOException();
        try (ZipFile contents = new ZipFile(apk)) {
            if (contents.getEntry("lib/arm64-v8a/libreeflat_android.so") == null || contents.getEntry("lib/arm64-v8a/libnsh.so") == null) throw new IOException();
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
}
