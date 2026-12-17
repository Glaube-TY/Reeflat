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
import java.io.IOException;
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

    private final File directory;
    private volatile UpdateTransfer transfer;
    private long receivedBytes;
    private String downloadSource;

    private ReeflatUpdates(android.app.Application application) {
        context = application;
        directory = new File(application.getCacheDir(), "updates");
        worker.execute(() -> UpdateTransfer.cleanup(directory));
        network = Mobile.newUpdateNetwork(new AndroidNetworkProxy(application));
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
        return new JSONObject(Mobile.applicationUpdatePreferences(context.getFilesDir().getCanonicalPath(), action, input.toString()));
    }

    private JSObject publish(String phase, JSONObject prefs, String code) {
        return publish(phase, prefs, code, null, 0);
    }

    private JSObject publish(String phase, JSONObject prefs, String code, String event, long started) {
        JSObject next = new JSObject();
        next.put("sequence", ++sequence);
        next.put("bootPending", journal.bootPending());
        if (journal.notice() != null) next.put("postUpdate", journal.notice());
        next.put("phase", phase);
        if ("downloading".equals(phase)) {
            next.put("progress", new JSObject().put("receivedBytes", receivedBytes).put("totalBytes", offer.size()));
        }
        next.put("taskId", transfer != null ? transfer.taskId : state == null || "checking".equals(phase) || "idle".equals(phase)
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
            candidate.put("source", downloadSource == null ? offer.source() : downloadSource);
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

    private boolean locked() {
        return state != null && ("restart_required".equals(state.optString("phase")) || "handoff".equals(state.optString("phase")));
    }

    void returned(ReeflatPlugin plugin) {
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

    JSObject configure(JSONObject input) throws Exception {
        if (locked()) return state;
        JSONObject prefs = preferences("configure", input);
        if (state == null || !prefs.optString("channel").equals(state.optString("channel"))) {
            offer = null;
            clearCandidate();
            return publish("idle", prefs, null);
        }
        return publish(state.optString("phase"), prefs, state.optString("code"));
    }

    private String check(String channel) throws Exception {
        diagnostic = null;
        JSONObject checked = new JSONObject(network.check(context.getFilesDir().getCanonicalPath(), BuildConfig.VERSION_NAME, channel));
        diagnostic = checked.optJSONObject("diagnostic");
        if (!checked.has("manifest")) {
            return switch (diagnostic.optString("stage")) {
                case "stale" -> "ahead";
                case "empty" -> "empty";
                default -> "unavailable";
            };
        }
        if (!(checked.opt("manifest") instanceof String raw)) throw new IOException();
        offer = ReleaseUpdate.parse(raw, diagnostic, channel, context.getPackageName(), BuildConfig.VERSION_NAME,
            BuildConfig.VERSION_CODE, Build.VERSION.SDK_INT, Arrays.asList(Build.SUPPORTED_ABIS).contains("arm64-v8a"));
        return offer == null ? "current" : "available";
    }

    JSObject run(String action, String taskId, String version, ReeflatPlugin plugin) throws Exception {
        if (locked()) return state;
        JSONObject prefs = snapshot().getJSONObject("preferences");
        String channel = prefs.getString("channel");
        if ("reportBoot".equals(action)) {
            if (!journal.bootPending()) return state;
            String outcome = plugin.confirmUpdate();
            if (outcome.isEmpty()) return state;
            journal.finishBoot(BuildConfig.VERSION_NAME, BuildConfig.DEBUG ? "debug" : "release", outcome, System.currentTimeMillis());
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
            if (BuildConfig.DEBUG || !matchesOffer(channel, version) || !taskId.equals(state.optString("taskId"))) throw new IOException();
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
                    code = verified == null ? "update_download_failed" : "update_unavailable";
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
        if (BuildConfig.DEBUG) throw new IOException();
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
            (address, preferProxy) -> network.downloadProxy(context.getFilesDir().getCanonicalPath(), address, preferProxy), observer);
    }

    Intent installation(Activity activity, String channel, String version) throws Exception {
        if (BuildConfig.DEBUG || !matchesOffer(channel, version) || verified == null) throw new IOException();
        try {
            UpdateTransfer.verifyDigest(verified, offer);
            validatePackage(activity, verified);
        } catch (Exception failure) {
            clearCandidate();
            throw failure;
        }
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
}
