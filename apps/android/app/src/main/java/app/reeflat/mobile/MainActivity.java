package app.reeflat.mobile;

import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.res.Configuration;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import androidx.activity.OnBackPressedCallback;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.webkit.WebViewCompat;
import com.getcapacitor.BridgeActivity;

public class MainActivity extends BridgeActivity {
    boolean safeMode;
    StartupView startup;
    private static final int SAFE_INSETS = WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout();
    private String safeArea = "";
    private PackageInfo webViewPackage;
    private boolean webViewSupported;

    private void publishSafeArea() {
        if (!safeArea.isEmpty()) bridge.getWebView().evaluateJavascript(safeArea, null);
    }

    private void useEdgeToEdge() {
        var window = getWindow();
        WindowCompat.setDecorFitsSystemWindows(window, false);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.setStatusBarContrastEnforced(false);
            window.setNavigationBarContrastEnforced(false);
        }
        View decor = window.getDecorView();
        ViewCompat.setOnApplyWindowInsetsListener(decor, (view, insets) -> {
            Insets bars = insets.getInsets(SAFE_INSETS);
            boolean keyboard = insets.isVisible(WindowInsetsCompat.Type.ime());
            int keyboardHeight = keyboard ? insets.getInsets(WindowInsetsCompat.Type.ime()).bottom : 0;
            if (view.getPaddingBottom() != keyboardHeight) view.setPadding(0, 0, 0, keyboardHeight);
            float density = getResources().getDisplayMetrics().density;
            String next = "(()=>{const s=document.documentElement?.style;if(!s)return;"
                + "s.setProperty('--safe-area-inset-top','" + bars.top / density + "px');"
                + "s.setProperty('--safe-area-inset-right','" + bars.right / density + "px');"
                + "s.setProperty('--safe-area-inset-bottom','" + (keyboard ? 0 : bars.bottom / density) + "px');"
                + "s.setProperty('--safe-area-inset-left','" + bars.left / density + "px');})();";
            if (!next.equals(safeArea)) {
                safeArea = next;
                publishSafeArea();
            }
            // Older Android WebViews need the CSS fallback even with viewport-fit=cover.
            return new WindowInsetsCompat.Builder(insets).setInsets(SAFE_INSETS, Insets.NONE).build();
        });
        ViewCompat.requestApplyInsets(decor);
    }

    @Override
    public void setContentView(int layoutResource) {
        if (webViewSupported) {
            try {
                super.setContentView(layoutResource);
            } catch (RuntimeException | LinkageError failure) {
                webViewSupported = false;
            }
        }
    }

    @Override
    protected void load() {
        if (webViewSupported) {
            try {
                super.load();
            } catch (RuntimeException | LinkageError failure) {
                webViewSupported = false;
            }
        }
    }

    @Override
    public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        if (!webViewSupported && !startup.visible()) showWebViewUpdate();
    }

    private void showWebViewUpdate() {
        setTheme(R.style.Theme_Reeflat);
        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        boolean dark = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(dark ? 0xFF111317 : 0xFFF2F3F5);
        LinearLayout content = new LinearLayout(this);
        content.setOrientation(LinearLayout.VERTICAL);
        float density = getResources().getDisplayMetrics().density;
        int padding = Math.round(24 * density);
        int buttonHeight = Math.round(48 * density);
        content.setPadding(padding, padding, padding, padding);
        scroll.addView(content);
        ViewCompat.setOnApplyWindowInsetsListener(scroll, (view, insets) -> {
            Insets bars = insets.getInsets(SAFE_INSETS);
            content.setPadding(padding + bars.left, padding + bars.top, padding + bars.right, padding + bars.bottom);
            return insets;
        });
        TextView title = new TextView(this);
        title.setTextAppearance(android.R.style.TextAppearance_Material_Headline);
        title.setText(R.string.webview_update_title);
        title.setTextColor(dark ? 0xFFE6E9EE : 0xFF1D2228);
        ViewCompat.setAccessibilityHeading(title, true);
        content.addView(title);
        TextView detail = new TextView(this);
        detail.setTextAppearance(android.R.style.TextAppearance_Material_Body1);
        detail.setTextColor(dark ? 0xFFAEB5C0 : 0xFF4F5661);
        detail.setPadding(0, padding / 2, 0, padding);
        String unknown = getString(R.string.webview_not_detected);
        String packageName = webViewPackageName(unknown);
        String version = webViewPackage == null || webViewPackage.versionName == null || webViewPackage.versionName.trim().isEmpty()
            ? unknown : webViewPackage.versionName;
        detail.setText(getString(R.string.webview_update_detail, packageName, version, WebViewGate.MIN_WEBVIEW_MAJOR));
        content.addView(detail);
        Button update = new Button(this);
        update.setText(R.string.webview_update_store);
        update.setAllCaps(false);
        update.setMinimumHeight(buttonHeight);
        update.setOnClickListener(view -> openWebViewStore());
        content.addView(update, LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        Button retry = new Button(this);
        retry.setText(R.string.webview_update_retry);
        retry.setAllCaps(false);
        retry.setMinimumHeight(buttonHeight);
        retry.setOnClickListener(view -> recreate());
        var retryLayout = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        retryLayout.topMargin = Math.round(12 * density);
        content.addView(retry, retryLayout);
        setContentView(scroll);
        var bars = WindowCompat.getInsetsController(getWindow(), scroll);
        bars.setAppearanceLightStatusBars(!dark);
        bars.setAppearanceLightNavigationBars(!dark);
        ViewCompat.requestApplyInsets(scroll);
    }

    private String webViewPackageName(String fallback) {
        String name = webViewPackage == null ? null : webViewPackage.packageName;
        return name == null || name.trim().isEmpty() ? fallback : name;
    }

    private void openWebViewStore() {
        String packageName = webViewPackageName("com.google.android.webview");
        Uri location = new Uri.Builder().scheme("market").authority("details").appendQueryParameter("id", packageName).build();
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, location));
        } catch (ActivityNotFoundException | SecurityException unavailable) {
            Toast.makeText(this, R.string.webview_update_store_unavailable, Toast.LENGTH_LONG).show();
        }
    }

    @Override public void onStart() {
        super.onStart();
        startup.foreground(true);
    }

    @Override public void onStop() {
        startup.foreground(false);
        super.onStop();
    }

    @Override public void onDestroy() {
        startup.finish();
        super.onDestroy();
    }

    @Override protected void onRestoreInstanceState(Bundle state) {
        if (bridge != null && !safeMode && !startup.restarting()) super.onRestoreInstanceState(state);
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        startup = new StartupView(this);
        boolean recovery = startup.begin();
        safeMode = getIntent().getBooleanExtra("safe-mode", false);
        try {
            if (!recovery) webViewPackage = WebViewCompat.getCurrentWebViewPackage(this);
        } catch (RuntimeException | LinkageError unavailable) {
            webViewPackage = null;
        }
        boolean supported = webViewPackage != null && WebViewGate.isSupported(webViewPackage.versionName);
        webViewSupported = supported;
        if (webViewSupported) registerPlugin(ReeflatPlugin.class);
        super.onCreate(null);
        if (!recovery && !supported) {
            showWebViewUpdate();
            startup.finish();
            return;
        }
        startup.show();
        if (recovery || !webViewSupported || bridge == null) {
            startup.failure();
            return;
        }
        useEdgeToEdge();
        bridge.getWebView().setWebViewClient(new com.getcapacitor.BridgeWebViewClient(bridge) {
            @Override public void onPageCommitVisible(android.webkit.WebView view, String url) {
                super.onPageCommitVisible(view, url);
                publishSafeArea();
            }
            @Override public android.webkit.WebResourceResponse shouldInterceptRequest(android.webkit.WebView view, android.webkit.WebResourceRequest request) {
                if (request.getUrl().getPath().startsWith("/_reeflat-view/"))
                    return ((ReeflatPlugin) bridge.getPlugin("Reeflat").getInstance()).document(request.getUrl(), request.isForMainFrame());
                return super.shouldInterceptRequest(view, request);
            }
            @Override public boolean shouldOverrideUrlLoading(android.webkit.WebView view, android.webkit.WebResourceRequest request) {
                if (request.isForMainFrame() && request.getUrl().getPath().startsWith("/_reeflat-view/")) return true;
                return super.shouldOverrideUrlLoading(view, request);
            }
        });
        // Refuse Capacitor's legacy fallback: third-party frames must never reach the host bridge.
        bridge.getWebView().removeJavascriptInterface("androidBridge");
        bridge.getWebView().getSettings().setAllowFileAccess(false);
        bridge.getWebView().getSettings().setAllowContentAccess(false);
        getOnBackPressedDispatcher().addCallback(this, new OnBackPressedCallback(true) {
            @Override public void handleOnBackPressed() {
                if (startup.visible()) startup.close();
                else bridge.triggerJSEvent("reeflat-back", "window");
            }
        });
    }
}
