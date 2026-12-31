package com.longbridge.nsh;

import android.content.Context;
import android.content.res.Configuration;

public class ReeflatNshView extends NshView {
    private int uiMode;

    public ReeflatNshView(Context context) {
        super(context);
        uiMode = getResources().getConfiguration().uiMode;
    }

    static boolean nightModeChanged(int previous, int current) {
        return ((previous ^ current) & Configuration.UI_MODE_NIGHT_MASK) != 0;
    }

    @Override protected void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        int previous = uiMode;
        uiMode = configuration.uiMode;
        if (handle != 0 && nightModeChanged(previous, uiMode)) Native.fontsChanged(handle);
    }
}
