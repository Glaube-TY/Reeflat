package com.longbridge.nsh;

import android.content.res.Configuration;
import org.junit.Test;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

public class ReeflatNshViewTest {
    @Test public void invalidatesBothNightModeTransitions() {
        int light = Configuration.UI_MODE_TYPE_NORMAL | Configuration.UI_MODE_NIGHT_NO;
        int dark = Configuration.UI_MODE_TYPE_NORMAL | Configuration.UI_MODE_NIGHT_YES;
        assertTrue(ReeflatNshView.nightModeChanged(dark, light));
        assertTrue(ReeflatNshView.nightModeChanged(light, dark));
        assertTrue(ReeflatNshView.nightModeChanged(Configuration.UI_MODE_NIGHT_UNDEFINED, dark));
    }

    @Test public void ignoresRepeatedModeAndUnrelatedUiType() {
        int dark = Configuration.UI_MODE_TYPE_NORMAL | Configuration.UI_MODE_NIGHT_YES;
        assertFalse(ReeflatNshView.nightModeChanged(dark, dark));
        assertFalse(ReeflatNshView.nightModeChanged(dark, Configuration.UI_MODE_TYPE_DESK | Configuration.UI_MODE_NIGHT_YES));
    }
}
