package app.reeflat.mobile;

import org.junit.Test;
import static org.junit.Assert.*;

public class MobileAppearanceTest {
    @Test public void explicitModeWinsBeforeTheFirstFrame() {
        for (boolean systemDark : new boolean[]{false, true}) {
            assertTrue(MobileAppearance.dark(MobileAppearance.mode("dark"), systemDark));
            assertFalse(MobileAppearance.dark(MobileAppearance.mode("light"), systemDark));
            for (String mode : new String[]{null, "system", "invalid"}) {
                assertEquals(systemDark, MobileAppearance.dark(MobileAppearance.mode(mode), systemDark));
            }
        }
    }

    @Test public void onlyOpaqueRgbCrossesTheBridge() {
        assertEquals(0xff111317, MobileAppearance.opaqueColor("#111317"));
        assertEquals(0xfff2f3f5, MobileAppearance.opaqueColor("#F2f3F5"));
        for (String color : new String[]{"#123", "#1234", "#112233ff", "#ff112233", "#12345g", "#+00000", "red"}) {
            assertThrows(IllegalArgumentException.class, () -> MobileAppearance.opaqueColor(color));
        }
    }

    @Test public void chooseTheHigherContrastIconSet() {
        assertFalse(MobileAppearance.darkIcons(0));
        assertFalse(MobileAppearance.darkIcons(0.17f));
        assertTrue(MobileAppearance.darkIcons(0.18f));
        assertTrue(MobileAppearance.darkIcons(1));
    }
}
