package app.reeflat.mobile;

import android.app.Activity;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.ParcelFileDescriptor;
import android.os.Bundle;
import com.longbridge.nsh.NshView;
import com.longbridge.nsh.ReeflatNshView;
import android.util.Log;
import java.io.IOException;
import java.io.File;
import java.util.concurrent.CompletableFuture;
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
    private volatile CapsuleNavigation navigation;
    private volatile boolean preparing;
    private volatile boolean foreground;
    private static native boolean open(String path, AndroidSecrets secrets, boolean initialize, ReeflatNotifications notifications, AndroidNetworkProxy proxy, String name);
    private static native void close(String path);
    private static native String exchange(String path, String request);
    private static native String launcherIcon(String name,String encoded);
    private final LauncherLink launcher=new LauncherLink();
    private static native String importDocument(int descriptor);
    private ReeflatNotifications notifications;
    private static native String notification(String path, String kind, String encoded);
    private final ReminderPresses presses = new ReminderPresses();
    private boolean notificationReady;
    private Runnable notificationTimeout;
    private volatile long resumeSequence;
    private NshView view;
    private boolean surfaceReady;
    private static final int REQUEST_DOCUMENT = 42;
    private final MobileAccess access = new MobileAccess();
    private java.util.function.Consumer<Uri> document;
    private volatile boolean copying;
    private boolean guarded;
    private Runnable removeBack;

    private void guard(boolean enabled) {
        if (guarded == enabled) return;
        guarded = enabled;
        if (!enabled) hideKeyboard();
        if (removeBack != null) {
            removeBack.run();
            removeBack = null;
        }
        if (enabled && android.os.Build.VERSION.SDK_INT >= 33) {
            android.window.OnBackInvokedCallback callback = this::back;
            android.window.OnBackInvokedDispatcher dispatcher = getOnBackInvokedDispatcher();
            dispatcher.registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback);
            removeBack = () -> dispatcher.unregisterOnBackInvokedCallback(callback);
        }
    }

    private boolean keyboardVisible() {
        var insets = androidx.core.view.ViewCompat.getRootWindowInsets(view);
        return insets != null && insets.isVisible(androidx.core.view.WindowInsetsCompat.Type.ime());
    }

    private void hideKeyboard() {
        androidx.core.view.WindowCompat.getInsetsController(getWindow(), view)
            .hide(androidx.core.view.WindowInsetsCompat.Type.ime());
    }

    private void back() {
        if (keyboardVisible()) {
            hideKeyboard();
            return;
        }
        if (!view.handleBack() && guarded) view.send("back", null);
    }

    @Override public boolean onKeyUp(int keyCode, android.view.KeyEvent event) {
        if (keyCode == android.view.KeyEvent.KEYCODE_BACK && guarded && !event.isCanceled()) {
            back();
            return true;
        }
        return super.onKeyUp(keyCode,event);
    }

    private String appearanceMode() {
        return MobileAppearance.mode(getSharedPreferences("reeflat.appearance", MODE_PRIVATE).getString("reeflat.appearanceMode", "system"));
    }

    private void applyStartupCanvas(String mode, Configuration configuration) {
        boolean systemDark = (configuration.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        applyCanvas(getColor(MobileAppearance.dark(mode, systemDark) ? R.color.reeflat_canvas_dark : R.color.reeflat_canvas_light));
    }

    @Override public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        if (view != null && !surfaceReady) applyStartupCanvas(appearanceMode(), configuration);
    }

    private void applyCanvas(int color) {
        getWindow().setBackgroundDrawable(new ColorDrawable(color));
        view.setBackgroundColor(color);
        boolean darkIcons = MobileAppearance.darkIcons(Color.luminance(color));
        var controller = androidx.core.view.WindowCompat.getInsetsController(getWindow(), view);
        controller.setAppearanceLightStatusBars(darkIcons);
        controller.setAppearanceLightNavigationBars(darkIcons);
    }

    private void registerMobile() {
        view.handle("navigation.guard", (request, reply) -> {
            guard(Boolean.TRUE.equals(request));
            reply.resolve(true);
        });
        view.handle("surface.appearance", (request, reply) -> {
            if (!(request instanceof String encoded)) {
                reply.reject("invalid_argument");
                return;
            }
            int color;
            try {
                JSONObject surface = new JSONObject(encoded);
                color = MobileAppearance.opaqueColor(surface.getString("color"));
            } catch (org.json.JSONException | IllegalArgumentException failure) {
                reply.reject("invalid_argument");
                return;
            }
            applyCanvas(color);
            surfaceReady = true;
            reply.resolve(true);
        });
        view.handle("claimToast", (request, reply) -> reply.resolve(updateForeground() && request instanceof String id && access.claim(id)));
        view.handle("notification.ready", (request, reply) -> {
            if (!Boolean.TRUE.equals(request) || isDestroyed()) {
                reply.reject("invalid_argument");
                return;
            }
            notificationReady = true;
            reply.resolve(true);
            deliverNotification();
        });
        view.handle("notification.ack", (request, reply) -> {
            try {
                if (!(request instanceof String packet) || packet.length() > 128) throw new IllegalArgumentException();
                JSONObject ack = new JSONObject(packet);
                String status = ack.getString("status");
                if (ack.length() != 2 || !presses.acknowledge(ack.getString("deliveryId"), status, android.os.SystemClock.elapsedRealtime())) {
                    reply.reject("rejected");
                    return;
                }
                Log.i("ReeflatNotice", status);
                view.removeCallbacks(notificationTimeout);
                reply.resolve(true);
                deliverNotification();
            } catch (org.json.JSONException | IllegalArgumentException invalid) {
                reply.reject("invalid_argument");
            }
        });
        view.handle("cancel", (request, reply) -> reply.resolve(request instanceof String id && "true".equals(updateControl("cancel",id))));
        view.handle("notification.permission", (request, reply) -> {
            try {
                boolean granted = android.os.Build.VERSION.SDK_INT < 33 || checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) == android.content.pm.PackageManager.PERMISSION_GRANTED;
                reply.resolve(new JSONObject(notifications.alarmStatus()).put("granted",granted && "granted".equals(notifications.permission())).toString());
            } catch (Exception failure) { reply.reject("capability_unavailable"); }
        });
        for (String channel : new String[]{"notification.settings","alarm.settings","application.link","account.wechat.open","account.checkout.open"}) {
            view.handle(channel,(request,reply)->{
                try {
                    if (!updateForeground()) throw new IOException();
                    Intent intent;
                    if (channel.equals("notification.settings")) {
                        intent = new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName());
                    } else if (channel.equals("alarm.settings")) {
                        if (android.os.Build.VERSION.SDK_INT < 31) throw new IOException();
                        intent = new Intent(android.provider.Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM, Uri.parse("package:"+getPackageName()));
                    } else {
                        JSONObject input = new JSONObject((String)request);
                        String link = switch (channel) {
                            case "application.link" -> MobileAccess.link(input.getString("key"));
                            case "account.checkout.open" -> access.consume(input.getString("checkoutId"), android.os.SystemClock.elapsedRealtime());
                            default -> access.authorize(input.getString("uri"));
                        };
                        intent = new Intent(Intent.ACTION_VIEW,Uri.parse(link)).addCategory(Intent.CATEGORY_BROWSABLE);
                    }
                    startActivity(intent);
                    reply.resolve("true");
                } catch (Exception failure) { reply.reject("capability_unavailable"); }
            });
        }
        for (String channel : new String[]{"application.info","lifecycle.startup","network.proxy.read","network.proxy.write"}) {
            view.handle(channel,(request,reply)->worker.execute(()->{
                try {
                    lease.ready.get(30, TimeUnit.SECONDS);
                    if (isDestroyed() || preparing || copying) throw new IOException();
                    JSONObject input = new JSONObject((String)request);
                    String response = switch (channel) {
                        case "application.info" -> updateControl("info","");
                        case "lifecycle.startup" -> updateControl("startup",String.valueOf(input.getBoolean("safe")));
                        default -> {
                            String mode = updateControl("proxy",channel.endsWith("write") ? input.getString("mode") : "");
                            if (mode == null) throw new IOException();
                            yield JSONObject.quote(mode);
                        }
                    };
                    if (response == null) throw new IOException();
                    runOnUiThread(()->{
                        if (isDestroyed()) return;
                        reply.resolve(response);
                        if (channel.equals("lifecycle.startup")) recreate();
                    });
                } catch (Exception failure) { runOnUiThread(()->reply.reject("capability_unavailable")); }
            }));
        }
        view.handle("difference.progress",(request,reply)->reply.resolve(copying ? updateControl("progress","") : "null"));
        view.handle("attachment.open",(request,reply)->worker.execute(()->{
            try {
                JSONObject input=new JSONObject((String)request);
                String name=input.getString("name");
                Attachment.checkName(name);
                File directory=new File(getCacheDir(),"attachments/"+java.util.UUID.randomUUID());
                if (!directory.mkdirs()) throw new IOException();
                File copy=new File(directory,name);
                try (ParcelFileDescriptor descriptor=ParcelFileDescriptor.open(copy,ParcelFileDescriptor.MODE_CREATE|ParcelFileDescriptor.MODE_WRITE_ONLY)) {
                    JSONObject fields=new JSONObject().put("descriptor",descriptor.getFd()).put("ticket",input.getString("ticket")).put("open",name);
                    if (!"true".equals(updateControl("attachment",fields.toString()))) throw new IOException();
                }
                Uri uri=androidx.core.content.FileProvider.getUriForFile(this,getPackageName()+".attachments",copy);
                Intent intent=new Intent(Intent.ACTION_VIEW).setDataAndType(uri,getContentResolver().getType(uri)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                runOnUiThread(()->{
                    try {startActivity(intent);reply.resolve("true");}
                    catch (RuntimeException failure){reply.reject("viewer_unavailable");}
                });
            } catch(Exception failure){runOnUiThread(()->reply.reject("viewer_unavailable"));}
        }));
        for (String action : new String[]{"preview","paste"}) view.handle("attachment."+action,(request,reply)->worker.execute(()->{
            String preview=updateControl(action,(String)request);
            runOnUiThread(()->{
                if (preview==null) reply.reject("preview_unavailable");
                else reply.resolve(preview);
            });
        }));
        for (String channel : new String[]{"difference.upload","application.save","attachment.pick","document.pick","extension.upload"}) {
            view.handle(channel,(request,reply)->{
                if (!updateForeground() || preparing || document != null || copying || completeImport != null) { reply.reject("busy");return; }
                try {
                    boolean note = channel.equals("document.pick");
                    boolean pick = channel.equals("attachment.pick") || note;
                    boolean extension = channel.equals("extension.upload");
                    boolean upload = pick || extension || channel.equals("difference.upload");
                    JSONObject input = new JSONObject((String)request);
                    String kind = note ? "note" : pick ? "pick" : extension ? "extension" : upload ? "upload" : input.getString("kind");
                    boolean report = kind.equals("diagnostics");
                    boolean attachment = kind.equals("attachment");
                    if (!upload && !report && !attachment && !kind.equals("difference")) throw new IOException();
                    String title = attachment ? input.getString("name") : report ? "diagnostics.txt" : "difference.zip";
                    if (attachment) Attachment.checkName(title);
                    byte[] payload = attachment && !input.has("ticket") ? Attachment.decode(title,input.getString("contentBase64")) : null;
                    Intent picker = new Intent(upload ? Intent.ACTION_OPEN_DOCUMENT : Intent.ACTION_CREATE_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE).setType(pick ? "*/*" : attachment ? "application/octet-stream" : report ? "text/plain" : "application/zip");
                    if (note) picker.putExtra(Intent.EXTRA_MIME_TYPES,new String[]{"text/*","application/octet-stream"});
                    if (!upload) picker.putExtra(Intent.EXTRA_TITLE,title);
                    document = uri -> {
                        if (uri == null) { reply.resolve("false");return; }
                        copying = true;
                        worker.execute(()->{
                            try {
                                String response = transfer(uri, kind, input, payload);
                                runOnUiThread(()->{if (!isDestroyed()) reply.resolve(response);});
                            } catch (Exception failure) {
                                runOnUiThread(()->{if (!isDestroyed()) reply.reject("document_unavailable");});
                            } finally { copying = false; }
                        });
                    };
                    startActivityForResult(picker, REQUEST_DOCUMENT);
                } catch (Exception failure) { document=null;reply.reject("document_unavailable"); }
            });
        }
    }

    private String transfer(Uri uri, String kind, JSONObject input, byte[] payload) throws Exception {
        if (isDestroyed() || preparing) throw new IOException();
        android.content.ContentResolver resolver = getContentResolver();
        boolean reading = kind.equals("pick") || kind.equals("note") || kind.equals("extension");
        if (reading || kind.equals("attachment") && input.has("ticket")) {
            String name = "attachment";
            if (reading) {
                String column = android.provider.OpenableColumns.DISPLAY_NAME;
                try (android.database.Cursor row = resolver.query(uri, new String[]{column}, null, null, null)) {
                    if (row != null && row.moveToFirst() && !row.isNull(0)) name = row.getString(0);
                }
            }
            try (ParcelFileDescriptor descriptor = resolver.openFileDescriptor(uri, reading ? "r" : "w")) {
                if (descriptor == null) throw new IOException();
                JSONObject fields = new JSONObject().put("descriptor",descriptor.getFd());
                if (reading) fields.put("size",Attachment.size(descriptor.getStatSize()));
                else fields.put("ticket",input.getString("ticket"));
                if (kind.equals("note") || kind.equals("extension")) {
                    if (kind.equals("extension") && !MobileAccess.archive(name)) throw new IOException();
                    String staged = updateControl(kind.equals("note") ? "document" : "extension",fields.put("name",name).toString());
                    if (staged == null) throw new IOException();
                    return staged;
                }
                String answer = updateControl("attachment",fields.toString());
                if (reading) return new JSONObject(answer).put("name",name).toString();
                if (!"true".equals(answer)) throw new IOException();
                return answer;
            }
        }
        if (payload != null || kind.equals("diagnostics")) {
            if (payload == null) {
                String text = input.getString("content");
                if (text.length() > 1048576) throw new IOException();
                payload = text.getBytes(java.nio.charset.StandardCharsets.UTF_8);
            }
            try (java.io.OutputStream output = resolver.openOutputStream(uri, "wt")) {
                if (output == null) throw new IOException();
                output.write(payload);
            }
            return "true";
        }
        File file = File.createTempFile("difference-", ".zip", getCacheDir());
        try {
            JSONObject bridge = new JSONObject().put("file",file.getAbsolutePath());
            if (kind.equals("upload")) {
                String name;
                long size;
                String[] columns = {android.provider.OpenableColumns.DISPLAY_NAME,android.provider.OpenableColumns.SIZE};
                try (android.database.Cursor cursor = resolver.query(uri,columns,null,null,null)) {
                    if (cursor == null || !cursor.moveToFirst()) throw new IOException();
                    name = cursor.getString(0);
                    size = cursor.isNull(1) ? -1 : cursor.getLong(1);
                }
                if (!MobileAccess.archive(name)) throw new IOException();
                try (java.io.InputStream source = resolver.openInputStream(uri); java.io.FileOutputStream target = new java.io.FileOutputStream(file)) {
                    if (source == null) throw new IOException();
                    MobileAccess.copy(source,target,size,()->!isDestroyed());
                }
                if (isDestroyed()) throw new IOException();
                String response = updateControl("import",bridge.toString());
                if (response == null) throw new IOException();
                return new JSONObject(response).put("name",name).toString();
            }
            bridge.put("id",input.getString("id"));
            if (!"true".equals(updateControl("export",bridge.toString())) || isDestroyed()) throw new IOException();
            try (java.io.InputStream source = new java.io.FileInputStream(file); java.io.OutputStream target = resolver.openOutputStream(uri, "wt")) {
                if (target == null) throw new IOException();
                MobileAccess.copy(source,target,file.length(),()->!isDestroyed());
            }
            return "true";
        } finally {
            if (!file.delete()) Log.w("ReeflatDocument","Cache cleanup failed");
        }
    }

    private static final int PICK_DOCUMENT = 41;
    private java.util.function.Consumer<String> completeImport;

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent result) {
        super.onActivityResult(requestCode, resultCode, result);
        if (requestCode == REQUEST_DOCUMENT && document != null) {
            java.util.function.Consumer<Uri> complete = document;
            document = null;
            Uri selection = resultCode == RESULT_OK && result != null ? result.getData() : null;
            complete.accept(selection != null && "content".equals(selection.getScheme()) ? selection : null);
            return;
        }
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
                notificationReady = false;
                if (foreground) resumeReminders();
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
        if (intent == null) return "update_installer_unavailable";
        boolean permission = android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES.equals(intent.getAction());
        if (preflight && !permission) return "";
        var current = lease;
        var gate = navigation;
        String result = current.prepareInstallation(permission, () -> {
            gate.pause().get(30, TimeUnit.SECONDS);
            preparing = true;
            worker.submit(() -> {}).get(30, TimeUnit.SECONDS);
            if (!updateForeground() || lease != current) return "update_drafts_pending";
            current.ready.get(30, TimeUnit.SECONDS);
            String resultCode=updateControl("prepare",version);
            return resultCode == null ? "update_shutdown_failed" : resultCode;
        }, () -> {
            preparing = false;
            updateControl("release","");
            gate.resume();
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
            if (permission) return "update_installer_failed";
            if (!restoreHost()) return "update_shutdown_failed";
            updates.readBoot();
            return "update_installer_failed";
        }
    }

    private void acquire(){
        var gate = new CapsuleNavigation();
        navigation = gate;
        lease = hosts.acquire(() -> {
            File files = getFilesDir();
            File app = files.getParentFile();
            File storage = new File(app.getParentFile().getCanonicalFile(), app.getName());
            String path = new File(new File(storage, files.getName()), "reeflat-root").getAbsolutePath();
            AndroidSecrets secrets = new AndroidSecrets(path);
            if (!open(path,secrets,secrets.initialize,notifications,new AndroidNetworkProxy(getApplicationContext()), DeviceName.read(getContentResolver()))) throw new IOException("workspace_open_failed");
            ReeflatAlarmScheduler.rearm(getApplicationContext());
            return path;
        }, root -> {
            gate.retire().join();
            close(root);
        });
    }
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String startupMode = appearanceMode();
        updates=ReeflatUpdates.shared(getApplication());
        notifications = new ReeflatNotifications(getApplicationContext(), () -> ReeflatAlarmScheduler.rearm(getApplicationContext()));
        acquire();
        view = new ReeflatNshView(this) {
            private long keyboardBackDownTime = -1;

            @Override public boolean dispatchKeyEventPreIme(android.view.KeyEvent event) {
                if (event.getKeyCode() == android.view.KeyEvent.KEYCODE_BACK) {
                    if (event.getAction() == android.view.KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                        keyboardBackDownTime = guarded && keyboardVisible() ? event.getDownTime() : -1;
                    }
                    if (keyboardBackDownTime == event.getDownTime()) {
                        if (event.getAction() == android.view.KeyEvent.ACTION_UP) {
                            keyboardBackDownTime = -1;
                            if (!event.isCanceled()) hideKeyboard();
                        }
                        return true;
                    }
                }
                return super.dispatchKeyEventPreIme(event);
            }
        };
        view.setAppErrorListener(error -> Log.e("ReeflatView", ReeflatNshView.errorSummary(surfaceReady, error)));
        view.setParams(java.util.Collections.singletonMap("appearanceMode", startupMode));
        var window = getWindow();
        if (!MobileAppearance.systemDrawsEdgeToEdge(Build.VERSION.SDK_INT, getApplicationInfo().targetSdkVersion)) {
            androidx.core.view.WindowCompat.setDecorFitsSystemWindows(window, false);
            window.setStatusBarColor(Color.TRANSPARENT);
            window.setNavigationBarColor(Color.TRANSPARENT);
            if (Build.VERSION.SDK_INT >= 29) window.setStatusBarContrastEnforced(false);
        }
        if (Build.VERSION.SDK_INT >= 29) window.setNavigationBarContrastEnforced(false);
        setContentView(view);
        applyStartupCanvas(startupMode, getResources().getConfiguration());
        registerMobile();
        view.handle("update.logs",(request,reply)->updates.worker.execute(()->{
            try {
                String text=updates.journal.access(null,System.currentTimeMillis());
                String response=new JSONObject().put("ok",true).put("result",new JSONObject().put("text",text)).toString();
                runOnUiThread(()->reply.resolve(response));
            } catch(Exception failure) {
                runOnUiThread(()->reply.reject("diagnostics_unavailable"));
            }
        }));
        for (String channel : new String[]{"update.reportBoot","update.snapshot","update.configure","update.auto","update.check","update.download","update.cancel","update.install"}) view.handle(channel,(request,reply)->{
            try {
                if (!(request instanceof String raw) || raw.length()>4096) throw new IOException();
                JSONObject packet=new JSONObject(raw);
                String action=channel.substring(7);
                java.util.function.Consumer<JSONObject> resolve = result -> reply.resolve("{\"ok\":true,\"result\":"+result+"}");
                if ("cancel".equals(action)) {
                    if (!updates.cancel(packet.getString("taskId"))) reply.reject("busy");
                    else resolve.accept(updates.snapshot());
                    return;
                }
                if ("snapshot".equals(action)) {
                    resolve.accept(updates.snapshot());
                    return;
                }
                if ("reportBoot".equals(action)) {
                    updates.worker.execute(()->{
                        try {
                            JSONObject result=updates.run(action,"","",this);
                            runOnUiThread(()->resolve.accept(result));
                        } catch(Exception failure) {
                            runOnUiThread(()->reply.reject("update_unavailable"));
                        }
                    });
                    return;
                }
                if (!updates.busy.compareAndSet(false,true)) {reply.reject("busy");return;}
                updates.worker.execute(()->{
                    try {
                        lease.ready.get(30,TimeUnit.SECONDS);
                        if (isDestroyed() || preparing) throw new IOException();
                        JSONObject result="configure".equals(action) ? updates.configure(packet) :
                            updates.run(action,packet.optString("taskId"),packet.optString("version"),this);
                        runOnUiThread(()->resolve.accept(result));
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
                    .put("edition",BuildConfig.DEBUG ? "development" : "installed")
                    .put("system", system)
                    .put("network",updates.diagnostic())
                    .put("kernelVersion", BuildConfig.VERSION_NAME)
                    .put("version", BuildConfig.VERSION_NAME);
                reply.resolve(new org.json.JSONObject().put("ok", true).put("result", fields).toString());
            } catch (org.json.JSONException failure) {
                reply.reject("diagnostics_unavailable");
            }
        });
        view.handle("ready",(request,reply)->worker.execute(()->{
            try {
                lease.ready.get(30,TimeUnit.SECONDS);
                JSONObject seed = new JSONObject(updateControl("appearance",""));
                android.content.SharedPreferences appearance = getSharedPreferences("reeflat.appearance",MODE_PRIVATE);
                android.content.SharedPreferences.Editor imported = appearance.edit();
                if (!appearance.contains("language")) imported.putString("language",seed.optString("language","system"));
                if (!appearance.contains("reeflat.appearanceMode")) imported.putString("reeflat.appearanceMode",seed.optString("mode","system"));
                if (!imported.commit()) throw new IOException();
                String locale = getResources().getConfiguration().getLocales().get(0).toLanguageTag();
                String result = seed.put("language",appearance.getString("language","system")).put("systemLanguage",locale)
                    .put("mode",appearanceMode()).put("android",true).put("mobile",true).toString();
                runOnUiThread(()->reply.resolve(result));
            } catch (Exception failure) { runOnUiThread(()->reply.reject("appearance_unavailable")); }
        }));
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
            if (preparing || document != null || copying || completeImport != null || !"pick".equals(request)) {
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
        view.handle("launcher.icon",(request,reply)->worker.execute(()->{
            try{
                if(!(request instanceof String packet)||packet.length()>1400000)throw new IOException();
                JSONObject input=new JSONObject(packet);
                String result=launcherIcon(input.getString("name"),input.getString("contentBase64"));
                if(result==null)throw new IOException();
                runOnUiThread(()->reply.resolve(result));
            }catch(Exception invalid){runOnUiThread(()->reply.reject("invalid_argument"));}
        }));
        view.handle("launcher.link",(request,reply)->runOnUiThread(()->{
            try{
                if(!updateForeground()||!hasWindowFocus()||preparing||hosts.paused())throw new IOException();
                JSONObject input=new JSONObject((String)request);
                String uri=launcher.consume(lease,input.getString("surfaceId"),input.getString("uri"),android.os.SystemClock.uptimeMillis());
                startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse(uri)).addCategory(Intent.CATEGORY_BROWSABLE));
                reply.resolve("true");
            }catch(Exception invalid){launcher.reset();reply.reject("forbidden");}
        }));
        view.handle("command", (request, reply) -> {
            if (preparing || !(request instanceof String packet) || packet.length() > 1048576) {
                reply.reject("invalid_argument");
                return;
            }
            var current = lease;
            var gate = navigation;
            java.util.function.Consumer<String> dispatch = root -> {
                if (current != lease || gate != navigation || isDestroyed()) {
                    runOnUiThread(() -> reply.reject("capability_unavailable"));
                    return;
                }
                long requestedAt = android.os.SystemClock.elapsedRealtime();
                String response = exchange(root, packet);
                String projected = response;
                try {
                    String operation = new JSONObject(packet).optString("operationId");
                    if ((getApplicationInfo().flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0 && (operation.startsWith("platform.account.") || operation.startsWith("platform.sync."))) {
                        String code = new JSONObject(response).optString("code");
                        if (code.matches("[a-z_]{1,64}")) android.util.Log.w("ReeflatBroker", code);
                    }
                    if (operation.startsWith("platform.account.")) {
                        JSONObject envelope = new JSONObject(response);
                        JSONObject result = envelope.optJSONObject("result");
                        if (operation.equals("platform.account.checkout.start")) {
                            access.checkout(null, null, 0);
                            JSONObject action = result == null ? null : result.optJSONObject("action");
                            if (action != null && envelope.optBoolean("ok")) {
                                long duration = java.time.Instant.parse(action.getString("ticketExpiresAt")).toEpochMilli() - java.time.Instant.parse(result.getString("serverTime")).toEpochMilli();
                                access.checkout(result.getString("checkoutId"), action.getString("launchUrl"), requestedAt + Math.min(duration, 120000));
                                action.remove("launchUrl");
                                projected = envelope.toString();
                            }
                        } else if (operation.endsWith(".logout") || operation.endsWith(".revoke") || operation.endsWith(".login") || "device_revoked".equals(envelope.optString("code"))) access.checkout(null, null, 0);
                        if (operation.endsWith(".wechat.start")) access.remember(envelope.optBoolean("ok") && result != null ? result.optString("uri") : null);
                        else if (operation.endsWith(".logout") || operation.endsWith(".browser.start") || operation.endsWith(".browser.poll") && (result == null || !result.optBoolean("pending"))) access.remember(null);
                    }
                } catch (Exception invalid) {
                    access.remember(null);
                    access.checkout(null, null, 0);
                    if (packet.contains("platform.account.checkout.start")) projected = null;
                }
                String delivery = projected;
                runOnUiThread(() -> {
                    if (isDestroyed() || current != lease || delivery == null) reply.reject("capability_unavailable");
                    else {
                        if(packet.contains("launcher/launch")&&updateForeground()&&hasWindowFocus())try{
                            JSONObject frame=new JSONObject(packet);
                            JSONObject input=frame.getJSONObject("input");
                            JSONObject result=new JSONObject(response);
                            if("platform.views.invoke".equals(frame.getString("operationId"))&&"launcher/launch".equals(input.getString("operationId"))&&result.getBoolean("ok")&&result.getString("id").equals(frame.getString("id"))){
                                JSONObject link=result.getJSONObject("result");
                                if("client-required".equals(link.getString("state")))launcher.receipt(current,input.getString("surfaceId"),link.getString("uri"),android.os.SystemClock.uptimeMillis());
                            }
                        }catch(Exception invalid){launcher.reset();}
                        reply.resolve(delivery);
                    }
                });
            };
            if (CapsuleNavigation.matches(packet)) {
                if (!gate.start(() -> {
                    try {
                        dispatch.accept(current.ready.join());
                    } catch (RuntimeException error) {
                        runOnUiThread(() -> reply.reject("capability_unavailable"));
                    }
                })) reply.reject("Busy");
            } else {
                current.ready.thenAcceptAsync(dispatch, worker).exceptionally(error -> {
                    runOnUiThread(() -> reply.reject("capability_unavailable"));
                    return null;
                });
            }
        });
        if (!view.loadAssetBundle("nsh")) finish();
        activate(getIntent(), "create");
    }

    private void activate(Intent intent, String phase) {
        if (intent == null) return;
        String action;
        if (ReeflatNotifications.OPEN.equals(intent.getAction())) action = "open";
        else if (ReeflatNotifications.CENTER.equals(intent.getAction())) action = "center";
        else return;
        String result;
        try {
            result = presses.offer(ReeflatNotifications.token(intent), action, android.os.SystemClock.elapsedRealtime());
        } catch (RuntimeException invalid) {
            result = "invalid";
        }
        Log.i("ReeflatNotice", phase + " " + action + " " + result);
        if ("queued".equals(result)) deliverNotification();
    }

    private void resumeReminders() {
        var current = lease;
        long sequence = ++resumeSequence;
        ReeflatAlarmScheduler.resume(notifications);
        current.ready.thenAcceptAsync(path -> {
            if (!updateForeground() || preparing || lease != current || sequence != resumeSequence) return;
            try {
                var snapshot = ReeflatAlarmScheduler.handoff(this);
                if (snapshot.records() != null && !"true".equals(notification(path, "handoff", snapshot.records()))) throw new IOException();
                if (sequence != resumeSequence || lease != current || !updateForeground()) return;
                boolean ready = ReeflatAlarmScheduler.finishHandoff(this, notifications, snapshot);
                runOnUiThread(() -> {
                    if (sequence != resumeSequence || lease != current || !updateForeground()) return;
                    if (ready) deliverNotification();
                    else resumeReminders();
                });
            } catch (Exception failure) {
                ReeflatAlarmScheduler.report(failure);
            }
        }, worker);
    }

    private void rejectNotification(ReminderPresses.Press press, String reason) {
        if (!presses.discard(press)) return;
        view.removeCallbacks(notificationTimeout);
        Log.i("ReeflatNotice", reason);
        deliverNotification();
    }

    private void deliverNotification() {
        if (!notificationReady || !updateForeground() || preparing || !ReeflatAlarmScheduler.foreground(notifications)) return;
        long now = android.os.SystemClock.elapsedRealtime();
        var press = presses.begin(now);
        if (press == null) return;
        var current = lease;
        notificationTimeout = () -> rejectNotification(press, "timeout");
        view.postDelayed(notificationTimeout, press.deadline() - now);
        current.ready.thenAcceptAsync(path -> {
            try {
                if (lease != current || !updateForeground() || preparing || android.os.SystemClock.elapsedRealtime() >= press.deadline()
                    || !"granted".equals(notifications.permission())) throw new IOException();
                String receipt = ReeflatAlarmScheduler.takeClick(this, press.token());
                String route = receipt == null ? notification(path, "foreground", press.token()) : notification(path, "alarm", receipt);
                if (route == null) throw new IOException();
                ReeflatNotifications.cancel(this, press.token());
                JSONObject target = new JSONObject(route);
                if ("center".equals(press.action())) {
                    target = new JSONObject().put("center", true).put("jobId", target.optString("jobId", null));
                }
                long expires = System.currentTimeMillis() + press.deadline() - android.os.SystemClock.elapsedRealtime();
                String frame = new JSONObject().put("deliveryId", press.id()).put("expiresAt", expires).put("route", target).toString();
                runOnUiThread(() -> {
                    if (lease == current && notificationReady && updateForeground() && !preparing
                        && presses.publish(press, android.os.SystemClock.elapsedRealtime())) {
                        if (!view.send("notification.activate", frame)) rejectNotification(press, "rejected");
                    } else rejectNotification(press, "rejected");
                });
            } catch (Exception denied) {
                runOnUiThread(() -> rejectNotification(press, "rejected"));
            }
        }, worker);
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        activate(intent, "newIntent");
    }

    @Override protected void onResume() {
        super.onResume();
        foreground=true;
        if (updates != null && updates.journal.bootPending()) updates.worker.execute(()->{
            try { updates.run("reportBoot","","",this); } catch(Exception ignored) {}
        });
        updates.worker.execute(()->{ if(updateForeground()) updates.returned(this); });
        resumeReminders();
    }

    @Override public boolean dispatchTouchEvent(android.view.MotionEvent event){
        if(event.getActionMasked()==android.view.MotionEvent.ACTION_UP&&updateForeground()&&hasWindowFocus())launcher.gesture(lease,event.getEventTime());
        return super.dispatchTouchEvent(event);
    }

    @Override public boolean dispatchKeyEvent(android.view.KeyEvent event){
        if(event.getAction()==android.view.KeyEvent.ACTION_DOWN&&event.getRepeatCount()==0&&updateForeground()&&hasWindowFocus()&&(event.getKeyCode()==android.view.KeyEvent.KEYCODE_ENTER||event.getKeyCode()==android.view.KeyEvent.KEYCODE_DPAD_CENTER))launcher.gesture(lease,event.getEventTime());
        return super.dispatchKeyEvent(event);
    }

    @Override protected void onPause() {
        launcher.reset();
        foreground=false;
        ReeflatAlarmScheduler.pause(notifications);
        super.onPause();
    }

    @Override protected void onDestroy() {
        notificationReady = false;
        if (notificationTimeout != null) view.removeCallbacks(notificationTimeout);
        view.setAppErrorListener(null);
        guard(false);
        document = null;
        if (copying) updateControl("abort","");
        var current = lease;
        navigation.retire().thenRun(current::retire);
        view.destroy();
        ReeflatAlarmScheduler.pause(notifications);
        super.onDestroy();
    }
}

final class CapsuleNavigation {
    private boolean paused;
    private boolean retired;
    private CompletableFuture<Void> drained = CompletableFuture.completedFuture(null);

    static boolean matches(String packet) {
        try {
            var frame = com.google.gson.JsonParser.parseString(packet).getAsJsonObject();
            return new com.google.gson.JsonPrimitive("platform.views.invoke").equals(frame.get("operationId"))
                && new com.google.gson.JsonPrimitive("capsules/open-note").equals(frame.getAsJsonObject("input").get("operationId"));
        } catch (RuntimeException invalid) {
            return false;
        }
    }

    synchronized boolean start(Runnable command) {
        if (paused || retired || !drained.isDone()) return false;
        drained = CompletableFuture.runAsync(command, job -> new Thread(job, "CapsuleNavigation").start())
            .handle((value, failure) -> null);
        return true;
    }

    synchronized CompletableFuture<Void> pause() {
        paused = true;
        return drained;
    }

    synchronized void resume() {
        paused = false;
    }

    synchronized CompletableFuture<Void> retire() {
        retired = true;
        return drained;
    }
}
