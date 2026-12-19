package app.reeflat.mobile;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.drawable.ColorDrawable;
import android.net.Uri;
import android.os.Build;
import androidx.core.view.WindowCompat;
import androidx.webkit.WebViewCompat;
import androidx.activity.result.ActivityResult;
import app.reeflat.kernel.mobile.Host;
import app.reeflat.kernel.mobile.Mobile;
import app.reeflat.kernel.mobile.Reply;
import com.getcapacitor.JSObject;
import com.getcapacitor.Plugin;
import com.getcapacitor.PluginCall;
import com.getcapacitor.PluginMethod;
import com.getcapacitor.annotation.ActivityCallback;
import com.getcapacitor.annotation.CapacitorPlugin;
import com.getcapacitor.annotation.Permission;
import com.getcapacitor.annotation.PermissionCallback;
import org.json.JSONObject;
import java.io.File;
import java.io.FileInputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.FutureTask;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

@CapacitorPlugin(name = "Reeflat", permissions = @Permission(alias = "notifications", strings = android.Manifest.permission.POST_NOTIFICATIONS))
public class ReeflatPlugin extends Plugin {
    private final ThreadPoolExecutor executor = new ThreadPoolExecutor(2, 2, 0L, TimeUnit.MILLISECONDS, new ArrayBlockingQueue<>(32));
    private final ThreadPoolExecutor preferencesExecutor = new ThreadPoolExecutor(1, 1, 0L, TimeUnit.MILLISECONDS, new ArrayBlockingQueue<>(8));
    private volatile boolean updateReady;
    private volatile boolean preparing;
    private final java.util.concurrent.atomic.AtomicInteger pendingCalls = new java.util.concurrent.atomic.AtomicInteger();
    private ReeflatUpdates updates;
    private static final java.util.Map<String, ReeflatHostCoordinator<Host>> spaces = new java.util.concurrent.ConcurrentHashMap<>();
    private ReeflatHostCoordinator<Host> coordinator;
    private volatile ReeflatHostCoordinator<Host>.Lease lease;
    private AndroidNetworkProxy system;
    private final java.util.Set<String> delivered = new java.util.HashSet<>();
    private volatile boolean closed;
    private volatile boolean background;
    private boolean notificationSourcesReady;
    private int surfaceColor;
    private boolean lightSurface;
    private ReeflatNotifications reminders;
    private final java.util.Map<String, byte[]> documents = new java.util.HashMap<>();
    private int documentBytes;

    @PluginMethod public synchronized void renderDocument(PluginCall call) {
        String text = call.getString("document");
        if (closed || text == null || text.length() > 8 * 1024 * 1024 || documents.size() >= 64) { call.reject("limit_exceeded"); return; }
        byte[] body = text.getBytes(StandardCharsets.UTF_8);
        if (body.length > 8 * 1024 * 1024 || documentBytes + body.length > 32 * 1024 * 1024) { call.reject("limit_exceeded"); return; }
        String id = java.util.UUID.randomUUID().toString();
        documents.put(id, body); documentBytes += body.length;
        JSObject result = new JSObject(); result.put("id", id); result.put("url", "https://localhost/_reeflat-view/" + id); call.resolve(result);
    }

    @PluginMethod public synchronized void releaseDocument(PluginCall call) {
        byte[] body = documents.remove(call.getString("id", ""));
        if (body != null) documentBytes -= body.length;
        call.resolve();
    }

    synchronized android.webkit.WebResourceResponse document(android.net.Uri uri, boolean mainFrame) {
        byte[] body = null;
        if (!mainFrame && "https".equals(uri.getScheme()) && "localhost".equals(uri.getHost()) && uri.getPort() == -1 && uri.getQuery() == null)
            body = documents.get(uri.getLastPathSegment());
        return new android.webkit.WebResourceResponse("text/html", "UTF-8", body == null ? 404 : 200, body == null ? "Not Found" : "OK",
            java.util.Map.of("Cache-Control", "no-store", "X-Content-Type-Options", "nosniff", "Referrer-Policy", "no-referrer"),
            new java.io.ByteArrayInputStream(body == null ? new byte[0] : body));
    }

    @Override public void load() {
        system = new AndroidNetworkProxy(getContext());
        updates = ReeflatUpdates.shared(getActivity().getApplication());
        updates.listeners.add(this);
        reminders = new ReeflatNotifications(getContext(), () -> getActivity().runOnUiThread(() -> {
            if (!closed) notifyListeners("notificationsChanged", new JSObject());
        }));
        coordinator = spaces.computeIfAbsent(getContext().getFilesDir().getAbsolutePath(), path ->
            new ReeflatHostCoordinator<>((generation, phase) -> {
                if (BuildConfig.DEBUG) android.util.Log.i("ReeflatHost", "generation=" + generation + " phase=" + phase);
            }));
        acquire();
        activateNotification(getActivity().getIntent());
    }

    private void acquire() {
        cancelSearches();
        lease = coordinator.acquire(() -> {
            File installation = getContext().getFilesDir().getCanonicalFile();
            File root = new File(installation, "reeflat-root");
            AndroidSecrets secrets = new AndroidSecrets(root.getPath());
            reminders.apply(new JSONObject(Mobile.applicationNotifications(installation.getPath(), "")));
            return Mobile.openWithNetwork(root.getPath(), getContext().getCacheDir().getCanonicalPath(), Build.MODEL, secrets, reminders, system, secrets.initialize, ((MainActivity) getActivity()).safeMode);
        }, host -> {
            host.close();
            if (closed && !preferencesExecutor.awaitTermination(30, TimeUnit.SECONDS)) throw new IllegalStateException();
        });
        var outstanding = lease;
        var activity = (MainActivity) getActivity();
        outstanding.ready.thenAccept(host -> activity.runOnUiThread(() -> {
            if (!closed && outstanding == lease && !activity.isFinishing() && !activity.isDestroyed() && activity.startup.visible()) {
                activity.startup.loading(host);
            }
        }));
    }

    @PluginMethod public void startupEvent(PluginCall call) {
        MainActivity activity = (MainActivity) getActivity();
        String action = call.getString("action", "");
        String instance = call.getString("instance", "");
        String attempt = call.getString("attempt", "");
        activity.runOnUiThread(() -> {
            if (closed || activity.isFinishing() || activity.isDestroyed()) {
                call.reject("closed");
                return;
            }
            if ("failed".equals(action)) {
                activity.startup.failure();
                call.resolve();
                return;
            }
            Host host = lease.ready.isCompletedExceptionally() ? null : lease.ready.getNow(null);
            String stage = host == null ? "" : host.startupStage(instance, attempt);
            if (stage.isEmpty() || (!"stage".equals(action) && !"ready".equals(stage))) {
                call.reject("stale_launch");
                return;
            }
            switch (action) {
                case "stage" -> activity.startup.loading(host);
                case "ready" -> activity.startup.ready();
                case "restart", "safe" -> activity.startup.restart("safe".equals(action));
                default -> { call.reject("invalid_argument"); return; }
            }
            call.resolve();
        });
    }

    java.util.concurrent.CompletableFuture<Boolean> retireForRestart() {
        var current = lease;
        if (current == null || coordinator.paused()) return java.util.concurrent.CompletableFuture.completedFuture(false);
        cancelSearches();
        return current.ready.handle((host, failure) -> {
            if (failure != null) return java.util.concurrent.CompletableFuture.completedFuture("FAILED".equals(current.state()));
            return current.retireAndWait().thenApply(done -> done && coordinator.resumeAfterUpdate(true));
        }).thenCompose(result -> result);
    }

    @PluginMethod public void startupState(PluginCall call) {
        JSObject result = new JSObject();
        result.put("phase", lease.state());
        call.resolve(result);
    }

    @PluginMethod public void retryStartup(PluginCall call) {
        getActivity().runOnUiThread(() -> {
            if (closed) { call.reject("capability_unavailable"); return; }
            if (!coordinator.paused() && lease.ready.isCompletedExceptionally()) {
                acquire();
                updateBackground(background);
                if (!background) restoreAlarms();
            }
            startupState(call);
        });
    }

    private interface Request { String run(Host host) throws Exception; }
    private void submit(PluginCall call, Request request) {
        if (closed) { call.reject("capability_unavailable"); return; }
        CompletableFuture<Host> ready = lease.ready;
        try {
            executor.execute(() -> {
                if (closed) { call.reject("capability_unavailable"); return; }
                try {
                    String response = request.run(ready.get());
                    if (closed) return;
                    JSObject result = new JSObject();
                    result.put("response", response);
                    call.resolve(result);
                } catch (Exception error) {
                    call.reject("capability_unavailable");
                }
            });
        } catch (RejectedExecutionException error) { call.reject("limit_exceeded"); }
    }

    private final ConcurrentHashMap<String, Search> searches = new ConcurrentHashMap<>();

    private final class Search implements Reply {
        private final String id;
        private final PluginCall call;
        private final CompletableFuture<Host> ready = lease.ready;
        private final FutureTask<Void> task;
        private Host owner;

        Search(String id, String request, PluginCall call) {
            this.id = id;
            this.call = call;
            task = new FutureTask<>(() -> {
                try {
                    Host host = ready.get();
                    synchronized (this) {
                        if (searches.get(id) != this) return;
                        if (closed || lease.ready != ready) {
                            cancel();
                            return;
                        }
                        owner = host;
                        host.dispatch(request, this);
                    }
                } catch (Exception error) {
                    if (searches.remove(id, this)) call.reject("capability_unavailable");
                }
            }, null);
        }

        synchronized boolean cancel() {
            if (searches.get(id) != this) return false;
            if (owner != null) return owner.cancel(id);
            task.cancel(false);
            executor.remove(task);
            resolve("{\"ok\":false,\"code\":\"cancelled\"}");
            return true;
        }

        @Override public void resolve(String response) {
            if (!searches.remove(id, this) || closed || lease.ready != ready) return;
            JSObject result = new JSObject();
            result.put("response", response);
            call.resolve(result);
        }
    }

    @PluginMethod public void cancel(PluginCall call) {
        Search search = searches.get(call.getString("id", ""));
        JSObject result = new JSObject();
        result.put("cancelled", search != null && search.ready == lease.ready && search.cancel());
        call.resolve(result);
    }

    private void cancelSearches() {
        for (Search search : searches.values()) search.cancel();
    }

    @PluginMethod public void invoke(PluginCall call) {
        String request = call.getString("request");
        if (request == null || request.getBytes(StandardCharsets.UTF_8).length > 6 * 1024 * 1024) {
            call.reject("invalid_argument"); return;
        }
        if (closed || preparing || coordinator.paused()) { call.reject("capability_unavailable"); return; }
        if (request.contains("platform.search.query")) {
            try {
                JSONObject envelope = new JSONObject(request);
                if ("platform.search.query".equals(envelope.optString("operationId"))) {
                    String id = envelope.getString("id");
                    Search search = new Search(id, request, call);
                    if (id.length() != 36 || searches.putIfAbsent(id, search) != null) {
                        call.reject("invalid_argument"); return;
                    }
                    try {
                        executor.execute(search.task);
                    } catch (RejectedExecutionException error) {
                        if (searches.remove(id, search)) call.reject("capability_unavailable");
                    }
                    return;
                }
            } catch (org.json.JSONException error) {
                call.reject("invalid_argument"); return;
            }
        }
        CompletableFuture<Host> ready = lease.ready;
        boolean tracked = !request.contains("platform.events.next");
        if (tracked) pendingCalls.incrementAndGet();
        if (preparing || coordinator.paused()) {
            if (tracked) pendingCalls.decrementAndGet();
            call.reject("busy");
            return;
        }
        try {
            executor.execute(() -> {
                if (closed) {
                    if (tracked) pendingCalls.decrementAndGet();
                    call.reject("capability_unavailable");
                    return;
                }
                try {
                    ready.get().dispatch(request, new Reply() {
                        @Override public void resolve(String response) {
                            if (tracked) pendingCalls.decrementAndGet();
                            if (closed || lease.ready != ready) return;
                            JSObject result = new JSObject(); result.put("response", response); call.resolve(result);
                        }
                    });
                } catch (java.util.concurrent.ExecutionException error) {
                    if (tracked) pendingCalls.decrementAndGet();
                    String message = error.getCause().getMessage();
                    String code = message == null ? "" : message.split(":", 2)[0];
                    if (!code.matches("workspace_[a-z_]+|unsupported_format|unsafe_path|root_in_use")) code = "workspace_unavailable";
                    call.reject("workspace_unavailable", code);
                } catch (Exception error) {
                    if (tracked) pendingCalls.decrementAndGet();
                    call.reject("unknown");
                }
            });
        } catch (RejectedExecutionException error) {
            if (tracked) pendingCalls.decrementAndGet();
            call.reject("capability_unavailable");
        }
    }

    @PluginMethod public void applicationLanguage(PluginCall call) {
        if (closed) { call.reject("capability_unavailable"); return; }
        String preference = call.getString("preference", ""), legacy = call.getString("legacy", "");
        if (!preference.isEmpty() && !preference.equals("system") && !preference.equals("zh") && !preference.equals("en") ||
            !legacy.isEmpty() && !legacy.equals("zh") && !legacy.equals("en") ||
            !preference.isEmpty() && !legacy.isEmpty()) { call.reject("invalid_argument"); return; }
        try {
            preferencesExecutor.execute(() -> {
                if (closed) { call.reject("capability_unavailable"); return; }
                try {
                    String selected = Mobile.applicationLanguage(getContext().getFilesDir().getCanonicalPath(), preference, legacy);
                    JSObject result = new JSObject();
                    result.put("preference", selected);
                    result.put("languages", android.os.LocaleList.getDefault().toLanguageTags());
                    call.resolve(result);
                } catch (Exception error) { call.reject("application_settings_unavailable"); }
            });
        } catch (RejectedExecutionException error) { call.reject("capability_unavailable"); }
    }

    private JSObject systemAppearance(Configuration configuration) {
        boolean dark = (configuration.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        JSObject result = new JSObject();
        result.put("systemMode", dark ? "dark" : "light");
        return result;
    }

    @PluginMethod public void applicationAppearanceMode(PluginCall call) {
        if (closed) { call.reject("capability_unavailable"); return; }
        String mode = call.getString("mode", "");
        if (call.getData().has("mode") && !mode.equals("system") && !mode.equals("light") && !mode.equals("dark")) {
            call.reject("invalid_argument");
            return;
        }
        try {
            preferencesExecutor.execute(() -> {
                if (closed) { call.reject("capability_unavailable"); return; }
                try {
                    String selected = Mobile.applicationAppearanceMode(getContext().getFilesDir().getCanonicalPath(), mode);
                    JSObject result = systemAppearance(getContext().getResources().getConfiguration());
                    result.put("mode", selected);
                    call.resolve(result);
                } catch (Exception error) { call.reject("application_settings_unavailable"); }
            });
        } catch (RejectedExecutionException error) { call.reject("capability_unavailable"); }
    }

    @PluginMethod public void applicationNotifications(PluginCall call) {
        if (closed || reminders == null) { call.reject("capability_unavailable"); return; }
        String state = call.getString("state");
        Boolean enabled = call.getBoolean("enabled");
        Boolean preview = call.getBoolean("showPreview");
        boolean changing = state != null || enabled != null || preview != null;
        if (changing && (state == null || enabled == null || preview == null)) { call.reject("invalid_argument"); return; }
        CompletableFuture<Host> ready = lease.ready;
        try {
            preferencesExecutor.execute(() -> {
                if (closed) { call.reject("capability_unavailable"); return; }
                try {
                    Host host = ready.get();
                    if (changing) reminders.suspendPolicy();
                    String input = changing ? new JSObject().put("state", state).put("enabled", enabled).put("showPreview", preview).toString() : "";
                    JSObject policy = new JSObject(host.applicationNotifications(input));
                    reminders.apply(policy);
                    if (changing) host.refreshNotificationAlarms();
                    JSONObject alarms = new JSONObject(reminders.alarmStatus());
                    policy.put("permissionState", reminders.permission());
                    policy.put("backgroundMode", alarms.optString("backgroundMode", "while-running"));
                    policy.put("exactAlarmState", alarms.optString("exactAlarmState", "not-applicable"));
                    policy.put("backgroundPlanExpired", alarms.optBoolean("backgroundPlanExpired"));
                    call.resolve(policy);
                } catch (Exception error) {
                    if (changing) {
                        try {
                            reminders.apply(new JSONObject(ready.get().applicationNotifications("")));
                            ready.get().refreshNotificationAlarms();
                        } catch (Exception unreadable) { ReeflatAlarmScheduler.report(unreadable); }
                    }
                    String reason = error.getMessage();
                    call.reject("conflict".equals(reason) ? "conflict" : "application_settings_unavailable");
                }
            });
        } catch (RejectedExecutionException error) { call.reject("limit_exceeded"); }
    }

    @PluginMethod public void requestNotificationPermission(PluginCall call) {
        if (reminders == null || closed) { call.reject("capability_unavailable"); return; }
        if (Build.VERSION.SDK_INT >= 33 && getPermissionState("notifications") == com.getcapacitor.PermissionState.PROMPT) {
            requestPermissionForAlias("notifications", call, "notificationPermissionResult");
            return;
        }
        call.resolve(new JSObject().put("permissionState", reminders.permission()));
    }

    @PermissionCallback private void notificationPermissionResult(PluginCall call) {
        JSObject result = new JSObject();
        result.put("permissionState", reminders.permission());
        call.resolve(result);
        notifyListeners("notificationsChanged", result);
    }

    @PluginMethod public void openNotificationSettings(PluginCall call) {
        Intent intent = Build.VERSION.SDK_INT >= 26
            ? new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, getContext().getPackageName())
            : new Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", getContext().getPackageName(), null));
        getActivity().runOnUiThread(() -> {
            try { getActivity().startActivity(intent); call.resolve(); }
            catch (RuntimeException error) { call.reject("capability_unavailable"); }
        });
    }

    @PluginMethod public void openExactAlarmSettings(PluginCall call) {
        if (Build.VERSION.SDK_INT < 31 || closed) { call.reject("capability_unavailable"); return; }
        Intent intent = new Intent(android.provider.Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM,
            Uri.fromParts("package", getContext().getPackageName(), null));
        getActivity().runOnUiThread(() -> {
            try { getActivity().startActivity(intent); call.resolve(); }
            catch (RuntimeException error) { call.reject("capability_unavailable"); }
        });
    }

    @PluginMethod public void notificationSourcesReady(PluginCall call) {
        getActivity().runOnUiThread(() -> {
            if (closed) { call.reject("capability_unavailable"); return; }
            notificationSourcesReady = true;
            if (!background) restoreAlarms();
            call.resolve();
        });
    }

    private void restoreAlarms() {
        if (!notificationSourcesReady) return;
        if (preparing || coordinator.paused()) return;
        ReeflatHostCoordinator<Host>.Lease current = lease;
        current.ready.thenAcceptAsync(host -> {
            if (closed || preparing || coordinator.paused() || lease != current || background) return;
            long observedAt = System.currentTimeMillis();
            boolean restored = false;
            String[] tokens = ReeflatAlarmScheduler.activations();
            try {
                String records = ReeflatAlarmScheduler.handoff(getContext(), reminders);
                if (tokens.length == 0) host.restoreNotificationAlarms(records, "");
                for (String token : tokens) host.restoreNotificationAlarms(records, token);
                restored = true;
                if (!closed) ReeflatAlarmScheduler.acknowledge(getContext(), observedAt);
            } catch (Exception error) { ReeflatAlarmScheduler.report(error); }
            if (closed || preparing || coordinator.paused() || lease != current) return;
            ReeflatAlarmScheduler.finishHandoff(reminders, restored);
            ReeflatAlarmScheduler.rearm(getContext());
            host.refreshNotificationAlarms();
            getActivity().runOnUiThread(() -> {
                if (closed || preparing || coordinator.paused() || lease != current || background) return;
                for (String token : tokens) {
                    if (!delivered.add(token)) continue;
                    JSObject activation = new JSObject();
                    activation.put("token", token);
                    notifyListeners("notificationActivate", activation, true);
                }
                notifyListeners("notificationsChanged", new JSObject());
            });
        }, preferencesExecutor);
    }

    private void activateNotification(Intent intent) {
        if (intent == null || !ReeflatNotifications.OPEN.equals(intent.getAction())) return;
        String token = intent.getStringExtra(ReeflatNotifications.TOKEN);
        if (token == null || !token.matches("[A-Za-z0-9_-]{32}")) return;
        ReeflatAlarmScheduler.activate(token);
        intent.removeExtra(ReeflatNotifications.TOKEN);
    }

    @Override protected void handleOnNewIntent(Intent intent) {
        activateNotification(intent);
        if (!background && intent != null && ReeflatNotifications.OPEN.equals(intent.getAction())) restoreAlarms();
    }

    @PluginMethod public void notificationReceived(PluginCall call) {
        String token = call.getString("token", "");
        getActivity().runOnUiThread(() -> {
            if (closed || !delivered.remove(token) || !ReeflatAlarmScheduler.received(token)) { call.resolve(); return; }
            try {
                preferencesExecutor.execute(() -> {
                    try { ReeflatAlarmScheduler.markOpened(getContext(), token); }
                    catch (Exception error) { ReeflatAlarmScheduler.report(error); }
                });
            } catch (RejectedExecutionException error) { ReeflatAlarmScheduler.report(error); }
            call.resolve();
        });
    }

    private void updateBackground(boolean paused) {
        background = paused;
        if (coordinator.paused() || preparing) return;
        lease.ready.thenAcceptAsync(host -> {
            if (!closed) host.setBackground(background);
        }, preferencesExecutor);
    }

    @Override protected void handleOnConfigurationChanged(Configuration configuration) {
        notifyListeners("systemAppearanceChanged", systemAppearance(configuration));
        getBridge().getWebView().post(this::applySurfaceAppearance);
    }

    @Override protected void handleOnResume() {
        notifyListeners("systemAppearanceChanged", systemAppearance(getContext().getResources().getConfiguration()));
        applySurfaceAppearance();
        updateBackground(false);
        if (coordinator.paused()) {
            updates.worker.execute(() -> { if (!closed && !background) updates.returned(this); });
            return;
        }
        if (updateReady) scheduleUpdate(null, "auto");
        ReeflatAlarmScheduler.resume(reminders);
        restoreAlarms();
    }

    @Override protected void handleOnPause() {
        updateBackground(true);
        ReeflatAlarmScheduler.pause(reminders);
    }

    @PluginMethod public void applicationNetworkProxyMode(PluginCall call) {
        if (closed) { call.reject("capability_unavailable"); return; }
        String mode = call.getString("mode", "");
        if (!mode.isEmpty() && !"auto".equals(mode) && !"direct".equals(mode)) {
            call.reject("invalid_argument"); return;
        }
        try {
            preferencesExecutor.execute(() -> {
                if (closed) { call.reject("capability_unavailable"); return; }
                try {
                    String selected = Mobile.applicationNetworkProxyMode(getContext().getFilesDir().getCanonicalPath(), mode);
                    JSObject result = new JSObject();
                    result.put("mode", selected);
                    call.resolve(result);
                } catch (Exception error) { call.reject("capability_unavailable"); }
            });
        } catch (RejectedExecutionException error) { call.reject("capability_unavailable"); }
    }

    @PluginMethod public void applicationDiagnostics(PluginCall call) {
        android.content.pm.PackageInfo provider = WebViewCompat.getCurrentWebViewPackage(getContext());
        JSObject result = new JSObject();
        result.put("system", Build.VERSION.RELEASE);
        try { result.put("version", getContext().getPackageManager().getPackageInfo(getContext().getPackageName(), 0).versionName); }
        catch (android.content.pm.PackageManager.NameNotFoundException error) { call.reject("capability_unavailable"); return; }
        result.put("kernelVersion", Mobile.applicationVersion());
        result.put("network", updates.diagnostic());
        if (provider != null && WebViewGate.isSupported(provider.versionName)) {
            result.put("webViewPackage", provider.packageName);
            result.put("webViewVersion", provider.versionName);
        }
        call.resolve(result);
    }

    void updateChanged(JSObject snapshot) {
        if (!closed) notifyListeners("updatesChanged", snapshot);
    }

    boolean updateForeground() {
        return updateReady && !closed && !background;
    }

    boolean restoreHost() {
        if (closed || !coordinator.resumeAfterUpdate(updates.sameVersion())) return false;
        try {
            acquire();
            lease.ready.get(50, TimeUnit.SECONDS);
            preparing = false;
            getActivity().runOnUiThread(() -> {
                if (closed) return;
                reminders.pause(false);
                updateBackground(background);
                if (!background) {
                    ReeflatAlarmScheduler.resume(reminders);
                    restoreAlarms();
                }
                getBridge().getWebView().reload();
            });
            return true;
        } catch (Exception failure) {
            return false;
        }
    }

    String confirmUpdate() throws Exception {
        if (closed || preparing || coordinator.paused()) return "";
        return lease.ready.get(30, TimeUnit.SECONDS).confirmUpdate(BuildConfig.VERSION_NAME);
    }

    String startInstaller(String channel, String version, boolean preflight) throws Exception {
        Activity activity = getActivity();
        Intent intent = updates.installation(activity, channel, version);
        boolean permission = android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES.equals(intent.getAction());
        if (preflight && !permission) return "";
        var current = lease;
        String result = current.prepareInstallation(permission, () -> {
            preparing = true;
            cancelSearches();
            long deadline = android.os.SystemClock.elapsedRealtime() + 30000;
            while (pendingCalls.get() != 0) {
                if (android.os.SystemClock.elapsedRealtime() >= deadline) return "update_drain_timeout";
                Thread.sleep(25);
            }
            preferencesExecutor.submit(() -> {}).get(30, TimeUnit.SECONDS);
            if (!updateForeground() || lease != current) return "update_drafts_pending";
            return current.ready.get(30, TimeUnit.SECONDS).prepareUpdate(version);
        }, () -> {
            preparing = false;
            current.ready.thenAccept(Host::releaseUpdate);
        }, () -> {
            if (!updateForeground() || lease != current) throw new IllegalStateException();
            ReeflatAlarmScheduler.pause(reminders);
            reminders.pause(true);
        });
        if (!permission && !result.isEmpty()) return result;
        FutureTask<Void> start = new FutureTask<>(() -> {
            if (!updateForeground()) throw new IllegalStateException();
            activity.startActivity(intent);
            return null;
        });
        try {
            if (!permission) updates.journal.begin(BuildConfig.VERSION_NAME, version, channel, System.currentTimeMillis());
            activity.runOnUiThread(start);
            start.get();
            return result;
        } catch (Exception failure) {
            if (permission) throw failure;
            if (!restoreHost()) return "update_shutdown_failed";
            updates.readBoot();
            return "update_unavailable";
        }
    }

    @PluginMethod public void updateLogs(PluginCall call) {
        try {
            preferencesExecutor.execute(() -> {
                JSObject reply = new JSObject();
                reply.put("text", updates.journal.access(null, System.currentTimeMillis()));
                call.resolve(reply);
            });
        } catch (RejectedExecutionException error) { call.reject("busy"); }
    }

    @PluginMethod public void applicationUpdate(PluginCall call) {
        if (closed) { call.reject("update_unavailable"); return; }
        String action = call.getString("action", "");
        if ("cancel".equals(action)) {
            if (!updates.cancel(call.getString("taskId", ""))) { call.reject("busy"); return; }
            try { call.resolve(updates.snapshot()); }
            catch (Exception failure) { call.reject("update_unavailable"); }
            return;
        }
        if ("snapshot".equals(action) || "configure".equals(action)) {
            try {
                preferencesExecutor.execute(() -> {
                    boolean configure = "configure".equals(action);
                    if (configure && !updates.busy.compareAndSet(false, true)) { call.reject("busy"); return; }
                    try {
                        call.resolve(configure ? updates.configure(call.getObject("preferences")) : updates.snapshot());
                    } catch (Exception failure) {
                        call.reject("update_unavailable");
                    } finally {
                        if (configure) updates.busy.set(false);
                    }
                });
            } catch (RejectedExecutionException error) { call.reject("busy"); }
            return;
        }
        if ("auto".equals(action)) updateReady = true;
        scheduleUpdate(call, action);
    }

    private void scheduleUpdate(PluginCall call, String action) {
        if (!updates.busy.compareAndSet(false, true)) {
            if (call != null) call.reject("busy");
            return;
        }
        updates.worker.execute(() -> {
            try {
                JSObject result = updates.run(action, call == null ? "" : call.getString("taskId", ""),
                    call == null ? "" : call.getString("version", ""), this);
                if (call != null) call.resolve(result);
            } catch (Exception error) {
                if (call != null) call.reject("update_unavailable");
            } finally {
                updates.busy.set(false);
            }
        });
    }

    @PluginMethod public void copyApplicationDiagnostics(PluginCall call) {
        String summary = call.getString("text");
        if (closed || summary == null || summary.isEmpty() || summary.length() > 4096 || summary.indexOf('\0') >= 0) {
            call.reject("invalid_argument"); return;
        }
        getBridge().executeOnMainThread(() -> {
            ClipboardManager clipboard = getContext().getSystemService(ClipboardManager.class);
            if (clipboard == null || !getActivity().hasWindowFocus()) { call.reject("clipboard_unavailable"); return; }
            try {
                clipboard.setPrimaryClip(ClipData.newPlainText("Reeflat", summary));
                call.resolve();
            } catch (RuntimeException error) { call.reject("clipboard_unavailable"); }
        });
    }

    private void applySurfaceAppearance() {
        if (closed || surfaceColor == 0) return;
        var window = getActivity().getWindow();
        var bars = WindowCompat.getInsetsController(window, window.getDecorView());
        bars.setAppearanceLightStatusBars(lightSurface);
        bars.setAppearanceLightNavigationBars(lightSurface);
        getBridge().getWebView().setBackgroundColor(surfaceColor);
        window.setBackgroundDrawable(new ColorDrawable(surfaceColor));
    }

    @PluginMethod public void setSurfaceAppearance(PluginCall call) {
        Integer rgb = call.getInt("rgb");
        Boolean light = call.getBoolean("light");
        if (light == null || rgb == null || rgb < 0 || rgb > 0xFFFFFF) { call.reject("invalid_argument"); return; }
        getBridge().executeOnMainThread(() -> {
            surfaceColor = 0xFF000000 | rgb;
            lightSurface = light;
            applySurfaceAppearance();
            call.resolve();
        });
    }


    @PluginMethod public void openLink(PluginCall call) {
        String uri = call.getString("uri");
        try {
            if (uri == null || uri.length() > 4096) throw new IllegalArgumentException();
            java.net.URI parsed = new java.net.URI(uri);
            if ((!"https".equals(parsed.getScheme()) && !"http".equals(parsed.getScheme())) || parsed.getHost() == null || parsed.getRawUserInfo() != null) throw new IllegalArgumentException();
            android.content.Intent intent = new android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(uri));
            intent.addCategory(android.content.Intent.CATEGORY_BROWSABLE);
            getActivity().startActivity(intent);
            call.resolve();
        } catch (Exception error) { call.reject("capability_unavailable"); }
    }

    @PluginMethod public void backgroundTask(PluginCall call) {
        getActivity().runOnUiThread(() -> {
            Activity activity = getActivity();
            if (closed || background || activity.isFinishing() || !activity.moveTaskToBack(false)) {
                call.reject("task_background_unavailable");
                return;
            }
            call.resolve();
        });
    }

    @PluginMethod public void finish(PluginCall call) {
        getActivity().runOnUiThread(() -> { call.resolve(); getActivity().finish(); });
    }

    private File syncDifference(String id) {
        if (closed || id == null || !id.matches("[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}")) return null;
        try {
            File archive = new File(getContext().getFilesDir().getCanonicalFile(), "reeflat-root/database/sync-differences/" + id + ".zip");
            return archive.equals(archive.getCanonicalFile()) && archive.isFile() && archive.length() > 0 && archive.length() <= 256L * 1024 * 1024 ? archive : null;
        } catch (java.io.IOException error) { return null; }
    }

    @PluginMethod public void saveSyncDifference(PluginCall call) {
        File archive = syncDifference(call.getString("id"));
        if (archive == null) { call.reject("invalid_argument"); return; }
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("application/zip").putExtra(Intent.EXTRA_TITLE, archive.getName());
        try { startActivityForResult(call, intent, "saveDifferenceResult"); }
        catch (Exception error) { call.reject("capability_unavailable"); }
    }

    @ActivityCallback private void saveDifferenceResult(PluginCall call, ActivityResult result) {
        if (call == null) return;
        if (result.getResultCode() != Activity.RESULT_OK) {
            JSObject reply = new JSObject(); reply.put("saved", false); call.resolve(reply); return;
        }
        Uri uri = result.getData() == null ? null : result.getData().getData();
        if (closed || uri == null || !"content".equals(uri.getScheme())) { call.reject("invalid_argument"); return; }
        try {
            executor.execute(() -> {
                File archive = syncDifference(call.getString("id"));
                if (archive == null) { call.reject("invalid_argument"); return; }
                long remaining = archive.length();
                try (FileInputStream input = new FileInputStream(archive);
                     OutputStream stream = getContext().getContentResolver().openOutputStream(uri, "wt")) {
                    if (stream == null) { call.reject("capability_unavailable"); return; }
                    byte[] buffer = new byte[65536];
                    int count;
                    while ((count = input.read(buffer)) != -1) {
                        if (closed || count > remaining) { call.reject("write_failed"); return; }
                        stream.write(buffer, 0, count);
                        remaining -= count;
                    }
                    if (remaining != 0) { call.reject("write_failed"); return; }
                } catch (Exception error) { call.reject("write_failed"); return; }
                JSObject reply = new JSObject(); reply.put("saved", true); call.resolve(reply);
            });
        } catch (RejectedExecutionException error) { call.reject("capability_unavailable"); }
    }

    @PluginMethod public void saveAttachment(PluginCall call) {
        String name = call.getString("name"), content = call.getString("contentBase64");
        if (closed || name == null || name.isBlank() || name.length() > 120 || name.endsWith(".") || name.endsWith(" ") ||
            name.codePoints().anyMatch(c -> c < 32 || "/\\:*?\"<>|".indexOf(c) >= 0) ||
            content == null || content.isEmpty() || content.length() > ((1024 * 1024 + 2) / 3) * 4) {
            call.reject("invalid_argument"); return;
        }
        Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, name);
        try { startActivityForResult(call, intent, "saveDocumentResult"); }
        catch (Exception error) { call.reject("capability_unavailable"); }
    }

    @ActivityCallback private void saveDocumentResult(PluginCall call, ActivityResult result) {
        if (call == null) return;
        if (result.getResultCode() != Activity.RESULT_OK) {
            JSObject reply = new JSObject(); reply.put("saved", false); call.resolve(reply); return;
        }
        Uri uri = result.getData() == null ? null : result.getData().getData();
        if (closed || uri == null || !"content".equals(uri.getScheme())) { call.reject("invalid_argument"); return; }
        try {
            executor.execute(() -> {
                byte[] bytes;
                try {
                    bytes = android.util.Base64.decode(call.getString("contentBase64", ""), android.util.Base64.NO_WRAP);
                } catch (IllegalArgumentException error) { call.reject("invalid_argument"); return; }
                if (bytes.length == 0 || bytes.length > 1024 * 1024) { call.reject("body_too_large"); return; }
                try (OutputStream stream = getContext().getContentResolver().openOutputStream(uri, "wt")) {
                    if (stream == null) { call.reject("capability_unavailable"); return; }
                    stream.write(bytes);
                } catch (Exception error) { call.reject("write_failed"); return; }
                JSObject reply = new JSObject(); reply.put("saved", true); call.resolve(reply);
            });
        } catch (RejectedExecutionException error) { call.reject("capability_unavailable"); }
    }

    @Override protected void handleOnDestroy() {
        closed = true;
        cancelSearches();
        executor.shutdownNow();
        preferencesExecutor.shutdownNow();
        if (lease != null) lease.retire();
        if (updates != null) updates.listeners.remove(this);
        if (reminders != null) {
            ReeflatAlarmScheduler.pause(reminders);
            reminders.pause(true);
        }
        synchronized (this) { documents.clear(); documentBytes = 0; }
        super.handleOnDestroy();
    }
}
