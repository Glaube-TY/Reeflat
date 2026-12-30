package app.reeflat.mobile;

import org.junit.Test;
import static org.junit.Assert.assertEquals;

public class DeviceNameTest {
    @Test public void chooseReadableName() {
        assertEquals("我的手机", DeviceName.suggest(" 我的手机 ", "Test Model", "Brand"));
        assertEquals("Test Model", DeviceName.suggest("X123456Y", "Test Model", "Brand"));
        assertEquals("Brand 手机", DeviceName.suggest(null, "X123456Y", "Brand"));
        assertEquals("Android 手机", DeviceName.suggest("", null, "unknown"));
    }
}
