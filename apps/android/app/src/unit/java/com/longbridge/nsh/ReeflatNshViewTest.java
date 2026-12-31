package com.longbridge.nsh;

import android.content.res.Configuration;
import org.junit.Test;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

public class ReeflatNshViewTest {
    @Test public void errorSummaryOmitsAllPayloadFields() {
        for (NshAppError.Kind kind : NshAppError.Kind.values()) {
            var error = new NshAppError(kind, "private-body payment password", "/private/path");
            boolean fatal = kind == NshAppError.Kind.LOAD || kind == NshAppError.Kind.STOPPED;
            String summary = kind.name() + (fatal ? " fatal" : " nonfatal");
            assertEquals("startup " + summary, ReeflatNshView.errorSummary(false, error));
            assertEquals("runtime " + summary, ReeflatNshView.errorSummary(true, error));
        }
    }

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
