package app.reeflat.mobile;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.Bundle;
import com.longbridge.nsh.NshView;
import android.widget.LinearLayout;
import android.util.Log;
import java.nio.file.Files;
import java.nio.charset.StandardCharsets;
import java.io.IOException;
import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    static {
        System.loadLibrary("reeflat_android");
    }

    private static final ExecutorService worker = Executors.newSingleThreadExecutor();
    private static final String GUEST_POLICY = "{\"host\":[\"reading\",\"result\"]}";
    private static native String exchange(String directory, String request);
    private static native String pluginCode(String directory);
    private static native long summary();
    private static native String specimen();
    private static native boolean isolate();
    private static native String importDocument(int descriptor);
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
            Log.i("ReeflatDocument", "ContentResolver sha256=" + digest);
            if (!isDestroyed()) finishImport.accept(digest);
        });
    }
    private LinearLayout stack;
    private NshView guest;
    private int generation;
    private NshView view;

    private void retire() {
        generation++;
        if (guest != null) {
            stack.removeView(guest);
            guest.destroy();
            guest = null;
        }
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String path = new File(getFilesDir(), "workbench").getAbsolutePath();
        view = new NshView(this);
        stack = new LinearLayout(this);
        stack.setOrientation(LinearLayout.VERTICAL);
        stack.addView(view, new LinearLayout.LayoutParams(-1, 0, 1));
        setContentView(stack);
        String example = specimen();
        if (example != null) {
            view.handle("ready", (request, reply) -> {
                if ("peer".equals(request)) {
                    view.postDelayed(() -> reply.resolve("\n## 预览 " + android.os.SystemClock.elapsedRealtime()), 950);
                } else if ("isolate".equals(request)) {
                    worker.execute(() -> reply.resolve(isolate()));
                } else if (request instanceof String && ((String) request).startsWith("proof:") && ((String) request).length() <= 134) {
                    Log.i("ReeflatProof", (String) request);
                }
            });
        }
        view.handle("extension", (request, reply) -> {
            retire();
            if ("close".equals(request)) return;
            int lease = generation;
            worker.execute(() -> {
                boolean fixture = example != null && "text-tools".equals(request);
                String source = fixture ? example : pluginCode(getFilesDir().getAbsolutePath());
                if (source == null) {
                    reply.reject("Invalid signature");
                    return;
                }
                String policy = fixture ? "{\"host\":[\"result\"]}" : GUEST_POLICY;
                File folder = new File(getCacheDir(), "guest");
                File bundle = new File(folder, "bundle.js");
                try {
                    Files.createDirectories(folder.toPath());
                    Files.write(new File(folder, "capabilities.json").toPath(), policy.getBytes(StandardCharsets.UTF_8));
                    Files.write(bundle.toPath(), source.getBytes(StandardCharsets.UTF_8));
                } catch (IOException failure) {
                    reply.reject("Cannot load plugin");
                    return;
                }
                runOnUiThread(() -> {
                    if (generation != lease) return;
                    guest = new NshView(this);
                    guest.setLimits(24, 512, 450, 120, 1500);
                    guest.setStorageDirectory(new File(getFilesDir(), "guest"));
                    if (!guest.setGrantedCapabilities(policy)) {
                        reply.reject("Policy");
                        retire();
                        return;
                    }
                    final boolean[] answered = {false};
                    final boolean[] used = {false};
                    guest.handle("reading", (operation, answer) -> {
                        if (fixture || generation != lease || used[0] || !"summary".equals(operation)) {
                            Log.i("ReeflatGuest", "Denied");
                            answer.reject("Denied");
                            return;
                        }
                        used[0] = true;
                        worker.execute(() -> {
                            long minutes = summary();
                            runOnUiThread(() -> {
                                if (generation == lease && minutes >= 0) answer.resolve(minutes);
                                else answer.reject("Expired");
                            });
                        });
                    });
                    guest.handle("result", (value, answer) -> {
                        if (generation == lease && !answered[0] && value instanceof String && ((String)value).length() <= 256) {
                            answered[0] = true;
                            reply.resolve(value);
                        }
                    });
                    guest.setErrorListener(message -> view.post(() -> {
                        if (lease != generation) return;
                        if (!answered[0]) reply.resolve("插件异常");
                        Log.i("ReeflatGuest", "Isolated");
                        retire();
                    }));
                    stack.addView(guest, new LinearLayout.LayoutParams(-1, (int)(104 * getResources().getDisplayMetrics().density)));
                    view.postDelayed(() -> {
                        if (generation == lease && !answered[0]) {
                            reply.resolve("插件超时");
                            retire();
                        }
                    }, 950);
                    guest.loadBundleFile(bundle);
                });
            });
        });
        view.handle("attachment", (request, reply) -> {
            if (completeImport != null || !"pick".equals(request)) {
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
        view.handle("reading", (request, reply) -> {
            if (!(request instanceof String) || ((String) request).length() > 4096) {
                reply.reject("Invalid request");
                return;
            }
            worker.execute(() -> reply.resolve(exchange(path, (String) request)));
        });
        if (!view.loadAssetBundle("nsh")) {
            finish();
        }
    }

    @Override
    protected void onDestroy() {
        retire();
        view.destroy();
        super.onDestroy();
    }
}
