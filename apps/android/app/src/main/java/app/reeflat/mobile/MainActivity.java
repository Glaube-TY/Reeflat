package app.reeflat.mobile;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.Bundle;
import com.longbridge.nsh.NshView;
import android.util.Log;
import java.io.IOException;
import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import org.json.JSONObject;

public final class MainActivity extends Activity {
    static {
        System.loadLibrary("reeflat_android");
    }

    private static final ExecutorService worker = Executors.newSingleThreadExecutor();
    private static final ReeflatHostCoordinator<String> hosts = new ReeflatHostCoordinator<>((elapsed, phase) -> Log.i("ReeflatHost", phase));
    private volatile ReeflatHostCoordinator<String>.Lease lease;
    static native String updateControl(String action, String input);
    private ReeflatUpdates updates;
    private volatile boolean preparing;
    private volatile boolean foreground;
    private static native boolean open(String path, AndroidSecrets secrets, boolean initialize, ReeflatNotifications notifications, AndroidNetworkProxy proxy);
    private static native void close(String path);
    private static native String exchange(String path, String request);
    private static native String importDocument(int descriptor);
    private ReeflatNotifications notifications;
    private NshView view;
    private static final int PICK_DOCUMENT = 41;
    private java.util.function.Consumer<String> completeImport;

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent result) {
        super.onActivityResult(requestCode, resultCode, result);
        if (requestCode != PICK_DOCUMENT || completeImport == null) return;
        java.util.function.Consumer<String> finishImport = completeImport;
        completeImport = null;
        Uri uri = resultCode == RESULT_OK && result != null ? result.getData() : null;
        if (uri == null || !"content".equals(uri.getScheme())) {
            finishImport.accept("");
            return;
        }
        worker.execute(() -> {
            String digest = null;
            try (ParcelFileDescriptor descriptor = getContentResolver().openFileDescriptor(uri, "r")) {
                if (descriptor != null) digest = importDocument(descriptor.detachFd());
            } catch (IOException | SecurityException failure) {
                Log.w("ReeflatDocument", "Cannot read selection");
            }
            revokeUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            if (!isDestroyed()) finishImport.accept(digest);
        });
    }
    boolean updateForeground() { return foreground && !isFinishing() && !isDestroyed(); }

    String confirmUpdate() throws Exception {
        if (!updateForeground() || preparing || hosts.paused()) return "";
        lease.ready.get(30,TimeUnit.SECONDS);
        String result=updateControl("confirm","");
        return result==null ? "" : result;
    }

    boolean restoreHost() {
        if (isDestroyed() || !hosts.resumeAfterUpdate(updates.sameVersion())) return false;
        try {
            acquire();
            lease.ready.get(50,TimeUnit.SECONDS);
            preparing=false;
            runOnUiThread(()->{
                if (isDestroyed()) return;
                notifications.pause(false);
                if (foreground) ReeflatAlarmScheduler.resume(notifications);
                view.loadAssetBundle("nsh");
            });
            return true;
        } catch (Exception failure) {
            return false;
        }
    }

    String startInstaller(String channel, String version, boolean preflight) throws Exception {
        Activity activity = this;
        Intent intent = updates.installation(activity, channel, version);
        boolean permission = android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES.equals(intent.getAction());
        if (preflight && !permission) return "";
        var current = lease;
        String result = current.prepareInstallation(permission, () -> {
            preparing = true;

            worker.submit(() -> {}).get(30, TimeUnit.SECONDS);
            if (!updateForeground() || lease != current) return "update_drafts_pending";
            current.ready.get(30, TimeUnit.SECONDS);
            String resultCode=updateControl("prepare",version);
            return resultCode == null ? "update_shutdown_failed" : resultCode;
        }, () -> {
            preparing = false;
            updateControl("release","");
        }, () -> {
            if (!updateForeground() || lease != current) throw new IllegalStateException();
            ReeflatAlarmScheduler.pause(notifications);
            notifications.pause(true);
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

    private void acquire(){
        String path = new File(getFilesDir(), "reeflat-root").getAbsolutePath();

        lease = hosts.acquire(() -> {
            AndroidSecrets secrets = new AndroidSecrets(path);
            if (!open(path, secrets, secrets.initialize, notifications, new AndroidNetworkProxy(getApplicationContext()))) throw new IOException("workspace_open_failed");
            ReeflatAlarmScheduler.rearm(getApplicationContext());
            return path;
        }, MainActivity::close);
    }
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        updates=ReeflatUpdates.shared(getApplication());
        notifications = new ReeflatNotifications(getApplicationContext(), () -> ReeflatAlarmScheduler.rearm(getApplicationContext()));
        acquire();
        view = new NshView(this);
        setContentView(view);
        view.handle("update.logs",(request,reply)->updates.worker.execute(()->{
            try {
                String text=updates.journal.access(null,System.currentTimeMillis());
                String response=new JSONObject().put("ok",true).put("result",new JSONObject().put("text",text)).toString();
                runOnUiThread(()->reply.resolve(response));
            } catch(Exception failure) {
                runOnUiThread(()->reply.reject("diagnostics_unavailable"));
            }
        }));
        view.handle("application.update",(request,reply)->{
            try {
                if (!(request instanceof String raw) || raw.length()>4096) throw new IOException();
                JSONObject packet=new JSONObject(raw);
                String action=packet.getString("action");
                if ("cancel".equals(action)) {
                    if (!updates.cancel(packet.getString("taskId"))) reply.reject("busy");
                    else reply.resolve(updates.snapshot().toString());
                    return;
                }
                if ("snapshot".equals(action)) {
                    reply.resolve(updates.snapshot().toString());
                    return;
                }
                if (!updates.busy.compareAndSet(false,true)) {reply.reject("busy");return;}
                updates.worker.execute(()->{
                    try {
                        lease.ready.get(30,TimeUnit.SECONDS);
                        if (isDestroyed() || preparing) throw new IOException();
                        JSONObject result="configure".equals(action) ? updates.configure(packet.getJSONObject("preferences")) :
                            updates.run(action,packet.optString("taskId"),packet.optString("version"),this);
                        runOnUiThread(()->reply.resolve(result.toString()));
                    } catch(Exception failure) {
                        runOnUiThread(()->reply.reject("update_unavailable"));
                    } finally {
                        updates.busy.set(false);
                    }
                });
            } catch(Exception failure) {
                reply.reject("update_unavailable");
            }
        });
        view.handle("application.diagnostics", (request, reply) -> {
            String system = android.os.Build.VERSION.RELEASE;
            if (!system.matches("[0-9]{1,6}(?:\\.[0-9]{1,8}){0,3}")) system = "";
            try {
                org.json.JSONObject fields = new org.json.JSONObject()
                    .put("system", system)
                    .put("network",updates.diagnostic())
                    .put("kernelVersion", BuildConfig.VERSION_NAME)
                    .put("version", BuildConfig.VERSION_NAME);
                reply.resolve(new org.json.JSONObject().put("ok", true).put("result", fields).toString());
            } catch (org.json.JSONException failure) {
                reply.reject("diagnostics_unavailable");
            }
        });
        view.handle("ready", (request, reply) -> {
            try {
                android.content.SharedPreferences appearance = getSharedPreferences("reeflat.appearance", MODE_PRIVATE);
                String locale = getResources().getConfiguration().getLocales().get(0).toLanguageTag();
                reply.resolve(new org.json.JSONObject()
                    .put("language", appearance.getString("language", "system"))
                    .put("systemLanguage", locale)
                    .put("mode", appearance.getString("reeflat.appearanceMode", "system"))
                    .put("safe", true).toString());
            } catch (org.json.JSONException failure) {
                reply.reject("appearance_unavailable");
            }
        });
        view.handle("appearance.preference", (request, reply) -> {
            if (!(request instanceof String preference) || preference.length() > 128) {
                reply.reject("invalid_argument");
                return;
            }
            try {
                org.json.JSONObject setting = new org.json.JSONObject(preference);
                String key = setting.getString("key");
                String value = setting.getString("value");
                boolean valid = setting.length() == 2 && switch (key) {
                    case "language" -> value.equals("system") || value.equals("zh") || value.equals("en");
                    case "reeflat.appearanceMode" -> value.equals("system") || value.equals("light") || value.equals("dark");
                    default -> false;
                };
                if (!valid) {
                    reply.reject("invalid_argument");
                    return;
                }
                worker.execute(() -> {
                    boolean stored = getSharedPreferences("reeflat.appearance", MODE_PRIVATE).edit().putString(key, value).commit();
                    runOnUiThread(() -> {
                        if (stored && !isDestroyed()) reply.resolve(value);
                        else reply.reject("appearance_save_failed");
                    });
                });
            } catch (org.json.JSONException failure) {
                reply.reject("invalid_argument");
            }
        });
        view.handle("attachment", (request, reply) -> {
            if (preparing || completeImport != null || !"pick".equals(request)) {
                reply.reject("Busy");
                return;
            }
            completeImport = digest -> {
                if (digest == null) reply.reject("Cannot import");
                else reply.resolve(digest);
            };
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*"), PICK_DOCUMENT);
        });
        view.handle("command", (request, reply) -> {
            if (preparing || !(request instanceof String packet) || packet.length() > 1048576) {
                reply.reject("invalid_argument");
                return;
            }
            lease.ready.thenAcceptAsync(root -> {
                String response = exchange(root, packet);
                runOnUiThread(() -> {
                    if (isDestroyed() || response == null) reply.reject("capability_unavailable");
                    else reply.resolve(response);
                });
            }, worker).exceptionally(error -> { runOnUiThread(() -> reply.reject("capability_unavailable")); return null; });
        });
        if (!view.loadAssetBundle("nsh")) finish();
        activate(getIntent());
    }

    private void activate(Intent intent) {
        if (intent != null && ReeflatNotifications.OPEN.equals(intent.getAction())) {
            String token = intent.getStringExtra(ReeflatNotifications.TOKEN);
            if (token != null && token.matches("[a-zA-Z0-9_-]{16,128}")) ReeflatAlarmScheduler.activate(token);
        }
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        activate(intent);
    }

    @Override protected void onResume() {
        super.onResume();
        foreground=true;
        updates.worker.execute(()->{ if(updateForeground()) updates.returned(this); });
        ReeflatAlarmScheduler.resume(notifications);
        lease.ready.thenRunAsync(() -> ReeflatAlarmScheduler.finishHandoff(notifications, !isDestroyed()), worker);
    }

    @Override protected void onPause() {
        foreground=false;
        ReeflatAlarmScheduler.pause(notifications);
        super.onPause();
    }

    @Override protected void onDestroy() {
        lease.retire();
        view.destroy();
        super.onDestroy();
    }
}
