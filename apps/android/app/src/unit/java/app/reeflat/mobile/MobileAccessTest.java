package app.reeflat.mobile;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import org.junit.Test;
import static org.junit.Assert.*;

public class MobileAccessTest {
    @Test public void bindsExactScanAndLimitsLinks() {
        MobileAccess access = new MobileAccess();
        String uri = "https://open.weixin.qq.com/connect/qrconnect?state=fixture";
        assertThrows(IllegalArgumentException.class, () -> access.authorize(uri));
        access.remember(uri);
        assertEquals(uri, access.authorize(uri));
        assertThrows(IllegalArgumentException.class, () -> access.authorize(uri+"x"));
        access.remember(null);
        assertThrows(IllegalArgumentException.class, () -> access.authorize(uri));
        assertThrows(IllegalArgumentException.class, () -> MobileAccess.link("file:private"));
        assertTrue(access.claim("a".repeat(64)));
        assertFalse(access.claim("a".repeat(64)));
        assertFalse(access.claim("bad"));
    }

    @Test public void documentsHaveBoundedSizeAndExactLength() throws IOException {
        byte[] bytes = new byte[16385];
        bytes[16384] = 11;
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        MobileAccess.copy(new ByteArrayInputStream(bytes), output, bytes.length, () -> true);
        assertArrayEquals(bytes, output.toByteArray());
        assertTrue(MobileAccess.archive("incoming.ZIP"));
        assertFalse(MobileAccess.archive("../incoming.zip"));
        assertFalse(MobileAccess.archive("incoming.zip.bin"));
        for (long size : new long[]{0, bytes.length+1, MobileAccess.MAX_BYTES+1}) {
            assertThrows(IOException.class, () -> MobileAccess.copy(new ByteArrayInputStream(bytes), output, size, () -> true));
        }
        assertThrows(IOException.class, () -> MobileAccess.copy(new ByteArrayInputStream(bytes), output, -1, () -> false));
    }
}
