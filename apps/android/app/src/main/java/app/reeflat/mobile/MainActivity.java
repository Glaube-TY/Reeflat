package app.reeflat.mobile;

import android.app.Activity;
import android.os.Bundle;
import com.longbridge.nsh.NshView;
import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    static {
        System.loadLibrary("reeflat_android");
    }

    private static final ExecutorService worker = Executors.newSingleThreadExecutor();
    private static native String exchange(String directory, String request);
    private NshView view;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String path = new File(getFilesDir(), "workbench").getAbsolutePath();
        view = new NshView(this);
        setContentView(view);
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
        view.destroy();
        super.onDestroy();
    }
}
