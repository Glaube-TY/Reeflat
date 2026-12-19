package app.reeflat.mobile;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.activity.OnBackPressedCallback;

import java.io.File;
import java.io.IOException;
import java.util.concurrent.CompletableFuture;
import app.reeflat.kernel.mobile.Host;
import org.json.JSONObject;
import org.json.JSONException;

final class StartupView {
    private final MainActivity activity;
    private final SharedPreferences journal;
    private final Handler clock = new Handler(Looper.getMainLooper());
    private final long started = SystemClock.elapsedRealtime();
    private final File marker;
    private final boolean zh;
    private final boolean dark;
    private final int margin;
    private ScrollView surface;
    private LinearLayout content;
    private TextView status;
    private boolean busy;
    private boolean failed;
    private boolean closed;
    private boolean fresh;
    private String stage = "kernel";
    private long changed = started;
    private Host kernel;
    private String rendered = "";

    StartupView(MainActivity owner) {
        activity = owner;
        journal = owner.getSharedPreferences("startup", Context.MODE_PRIVATE);
        marker = new File(owner.getFilesDir(), ".reeflat-safe-mode");
        Configuration config = owner.getResources().getConfiguration();
        zh = "zh".equals(config.getLocales().get(0).getLanguage());
        dark = (config.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        margin = Math.round(24 * owner.getResources().getDisplayMetrics().density);
    }

    boolean begin() {
        fresh = journal.contains("next") && journal.getBoolean("retired", false);
        boolean interrupted = journal.getBoolean("foreground", false);
        if (fresh) {
            boolean safe = journal.getBoolean("next", true);
            if (!setMode(safe)) return true;
            activity.getIntent().putExtra("safe-mode", safe);
        }
        boolean incomplete = journal.contains("next") && !fresh;
        if (!journal.edit().remove("next").remove("retired").putBoolean("foreground", true).commit()) return true;
        return incomplete || interrupted && !fresh;
    }

    boolean restarting() { return fresh; }
    boolean visible() { return surface != null && surface.isShown(); }

    void foreground(boolean active) {
        if (!closed && journal.getBoolean("foreground", false) != active) journal.edit().putBoolean("foreground", active).commit();
    }

    void show() {
        if (surface == null) {
            surface = new ScrollView(activity);
            surface.setFillViewport(true);
            surface.setClickable(true);
            surface.setBackgroundColor(dark ? 0xff17191e : 0xfff7f8fa);
            content = new LinearLayout(activity);
            content.setOrientation(LinearLayout.VERTICAL);
            content.setGravity(Gravity.CENTER);
            content.setPadding(margin, margin * 2, margin, margin * 2);
            surface.addView(content);
            activity.addContentView(surface, new ViewGroup.LayoutParams(-1, -1));
            activity.getOnBackPressedDispatcher().addCallback(activity, new OnBackPressedCallback(true) {
                @Override public void handleOnBackPressed() {
                    if (visible()) close();
                    else {
                        setEnabled(false);
                        activity.getOnBackPressedDispatcher().onBackPressed();
                    }
                }
            });
        }
        surface.setVisibility(View.VISIBLE);
        surface.bringToFront();
        content.removeAllViews();
        label("Reeflat", 26);
        status = label(zh ? "正在启动内核" : "Starting the kernel", 16);
        content.addView(new ProgressBar(activity));
        clock.removeCallbacksAndMessages(null);
        changed = SystemClock.elapsedRealtime();
        clock.postDelayed(this::observe, 500);
    }

    private TextView label(String title, int size) {
        TextView text = new TextView(activity);
        text.setText(title);
        text.setTextSize(size);
        text.setTextColor(dark ? 0xfff7f8fa : 0xff191d26);
        text.setGravity(Gravity.CENTER);
        text.setPadding(0, 0, 0, margin);
        content.addView(text);
        return text;
    }

    private Button option(String title, Runnable execute, boolean secondary) {
        Button choice = new Button(activity, null, secondary ? android.R.attr.borderlessButtonStyle : android.R.attr.buttonStyle);
        choice.setAllCaps(false);
        choice.setText(title);
        choice.setOnClickListener(view -> { if (!busy) execute.run(); });
        content.addView(choice, new LinearLayout.LayoutParams(-1, -2));
        return choice;
    }

    void loading(Host host) {
        kernel = host;
        observe();
    }

    private void syncAction(JSONObject state, String action) {
        if (kernel == null || closed) return;
        kernel.startupAction(state.optString("instance"), state.optString("spaceContext"), state.optString("attempt"), action);
        observe();
    }

    private void observe() {
        if (closed || busy || failed) return;
        long now = SystemClock.elapsedRealtime();
        if (kernel != null) {
            try {
                JSONObject state = new JSONObject(kernel.startupProgress());
                String next = state.getString("stage");
                if (!stage.equals(next)) changed = now;
                stage = next;
                String text = switch (stage) {
                    case "builtins" -> zh ? "正在准备内置模块" : "Preparing built-in modules";
                    case "extensions" -> zh ? "正在加载扩展" : "Loading extensions";
                    case "probe" -> zh ? "正在检查同步" : "Checking sync";
                    case "sync" -> zh ? "正在同步" : "Syncing";
                    case "verify" -> zh ? "正在验证" : "Verifying";
                    case "publish" -> zh ? "正在完成本机保存" : "Finishing local save";
                    case "draining" -> zh ? "正在安全停止同步" : "Stopping sync safely";
                    case "resuming" -> zh ? "正在等待重试" : "Waiting to retry";
                    case "syncFailed" -> zh ? "同步未完成，本机空间可用" : "Sync failed. Local space available";
                    case "joinFailed" -> zh ? "空间尚未加入" : "Space not yet joined";
                    default -> zh ? "正在打开工作台" : "Opening the workspace";
                };
                if (state.optBoolean("slow")) text += zh ? " · 连接较慢" : " · Slow connection";
                if (state.optLong("receivedBytes") > 0 && ("sync".equals(stage) || "verify".equals(stage))) {
                    text += "\n" + state.optLong("receivedBytes") + " B · " + state.optLong("appliedRecords") + (zh ? " 条已应用" : " applied");
                }
                if (!text.contentEquals(status.getText())) status.setText(text);
                var actions = state.getJSONArray("actions");
                String signature = state.getString("attempt") + stage + actions;
                if (!rendered.equals(signature)) {
                    rendered = signature;
                    content.removeViews(2, content.getChildCount() - 2);
                    boolean decision = "syncFailed".equals(stage) || "joinFailed".equals(stage);
                    if (!decision) content.addView(new ProgressBar(activity));
                    for (int i = 0; i < actions.length(); i++) {
                        String action = actions.getString(i);
                        switch (action) {
                            case "skip" -> option(zh ? "跳过同步直接进入" : "Skip sync and open", () -> syncAction(state, action), true);
                            case "wait" -> option(zh ? "继续等" : "Keep waiting", () -> syncAction(state, action), true);
                            case "retry" -> option(zh ? "重试同步" : "Retry sync", () -> syncAction(state, action), false);
                            case "local" -> option(zh ? "先进入软件" : "Open locally", () -> syncAction(state, action), false);
                            case "close" -> { if (decision) option(zh ? "直接关闭" : "Close", this::close, false); }
                        }
                    }
                }
            } catch (JSONException invalid) {
                failure();
                return;
            }
        }
        boolean timed = switch (stage) {
            case "sync", "verify", "publish", "syncFailed", "joinFailed", "resuming" -> false;
            default -> true;
        };
        if ("failed".equals(stage) || (timed && now - changed > 45000)) {
            failure();
            return;
        }
        clock.removeCallbacksAndMessages(null);
        clock.postDelayed(this::observe, 250);
    }

    void ready() {
        if (closed || busy || failed) return;
        clock.removeCallbacksAndMessages(null);
        surface.setVisibility(View.GONE);
        kernel = null;
    }

    void failure() {
        if (closed || busy) return;
        failed = true;
        show();
        clock.removeCallbacksAndMessages(null);
        content.removeViewAt(content.getChildCount() - 1);
        status.setText(zh ? "上次启动未完成" : "Startup did not finish");
        Button first = option(zh ? "直接重启软件" : "Restart", () -> restart(false), false);
        option(zh ? "以安全模式重启" : "Restart in safe mode", () -> restart(true), false);
        option(zh ? "直接关闭" : "Close", this::close, false);
        option(zh ? "复制故障摘要" : "Copy failure summary", this::copy, true);
        first.requestFocus();
    }

    private void copy() {
        String summary = "Android · " + BuildConfig.VERSION_NAME + " · " + (marker.exists() ? "safe" : "normal")
            + " · " + stage + " · " + (SystemClock.elapsedRealtime() - started) / 1000 + "s · startup interrupted";
        ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
        clipboard.setPrimaryClip(ClipData.newPlainText("Reeflat", summary));
    }

    private boolean setMode(boolean safe) {
        try {
            return safe ? marker.createNewFile() || marker.isFile() : !marker.exists() || marker.delete();
        } catch (IOException | SecurityException unavailable) {
            return false;
        }
    }

    void restart(boolean safe) {
        if (busy || closed) return;
        if (!journal.edit().remove("retired").putBoolean("next", safe).commit()) { failure(); return; }
        busy = true;
        show();
        status.setText(zh ? "正在关闭旧内核" : "Closing the kernel");
        var bridge = activity.getBridge();
        var plugin = bridge == null ? null : bridge.getPlugin("Reeflat");
        var result = plugin == null ? CompletableFuture.completedFuture(true)
            : ((ReeflatPlugin) plugin.getInstance()).retireForRestart();
        clock.postDelayed(() -> result.complete(false), 55000);
        result.whenComplete((done, error) -> activity.runOnUiThread(() -> {
            if (closed) return;
            if (error != null || !Boolean.TRUE.equals(done) || !journal.edit().putBoolean("retired", true).commit()) {
                journal.edit().remove("next").commit();
                busy = false;
                failure();
                status.setText(zh ? "旧内核尚未确认关闭" : "Kernel shutdown not confirmed");
                return;
            }
            if (bridge != null) {
                bridge.getWebView().stopLoading();
                bridge.getWebView().clearHistory();
            }
            activity.recreate();
        }));
    }

    void close() {
        if (closed || "publish".equals(stage) && !failed) return;
        journal.edit().remove("next").commit();
        finish();
        activity.finishAndRemoveTask();
    }

    void finish() {
        foreground(false);
        closed = true;
        clock.removeCallbacksAndMessages(null);
    }
}
