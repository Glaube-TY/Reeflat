package app.reeflat.mobile;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import org.junit.Test;
import static org.junit.Assert.*;

public class MobileAccessTest {
    @Test public void checkoutIsSingleUseAndFirstPartyOnly() {
        MobileAccess access = new MobileAccess();
        String page = "https://api.reeflat.cn/api/reeflat/checkout/launch";
        String ticket = "a".repeat(43);
        for (String uri : new String[]{page + "?ticket=" + ticket, page.replace("https:", "http:") + "#" + ticket,
            page.replace(".cn", ".cn.example.org") + "#" + ticket, page + "#" + ticket + "b", "alipays://pay"}) {
            access.checkout("order", uri, 10);
            assertThrows(IllegalArgumentException.class, () -> access.consume("order", 9));
        }
        access.checkout("order", page + "#" + ticket, 10);
        assertThrows(IllegalArgumentException.class, () -> access.consume("other", 9));
        access.checkout("order", page + "#" + ticket, 10);
        assertThrows(IllegalArgumentException.class, () -> access.consume("order", 10));
        access.checkout("order", page + "#" + ticket, 10);
        assertEquals(page + "#" + ticket, access.consume("order", 9));
        assertThrows(IllegalArgumentException.class, () -> access.consume("order", 9));
    }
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

    @Test public void differencesStreamAcrossTheOldSizeBoundary() throws IOException {
        long size = (4L << 30) + 9;
        java.io.InputStream input = new java.io.InputStream() {
            long remaining = size;
            public int read() { throw new AssertionError(); }
            public int read(byte[] buffer, int start, int length) {
                if (remaining == 0) return -1;
                int count = (int)Math.min(remaining, length);
                remaining -= count;
                return count;
            }
        };
        long[] written = {0};
        java.io.OutputStream output = new java.io.OutputStream() {
            public void write(int value) { throw new AssertionError(); }
            public void write(byte[] buffer, int start, int length) {
                assertTrue(length > 0 && length <= 256 << 10);
                written[0] += length;
            }
        };
        MobileAccess.copy(input, output, size, () -> true);
        assertEquals(size, written[0]);
    }

    @Test public void differencesRequireExactDeclaredLength() throws IOException {
        byte[] bytes = new byte[16385];
        bytes[16384] = 11;
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        MobileAccess.copy(new ByteArrayInputStream(bytes), output, bytes.length, () -> true);
        assertArrayEquals(bytes, output.toByteArray());
        assertTrue(MobileAccess.archive("incoming.ZIP"));
        assertFalse(MobileAccess.archive("../incoming.zip"));
        assertFalse(MobileAccess.archive("incoming.zip.bin"));
        for (long size : new long[]{-2, 0, bytes.length-1, bytes.length+1, Long.MAX_VALUE}) {
            assertThrows(IOException.class, () -> MobileAccess.copy(new ByteArrayInputStream(bytes), output, size, () -> true));
        }
        assertThrows(IOException.class, () -> MobileAccess.copy(new ByteArrayInputStream(bytes), output, -1, () -> false));
    }
}
