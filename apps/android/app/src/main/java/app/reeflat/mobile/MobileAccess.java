package app.reeflat.mobile;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.LinkedHashSet;
import java.util.Locale;
import java.util.function.BooleanSupplier;

final class MobileAccess {
    private final LinkedHashSet<String> claimed = new LinkedHashSet<>();
    private volatile String scan;
    private String order;
    private String payment;
    private long deadline;

    synchronized void checkout(String id, String issued, long until) {
        payment = issued != null && issued.matches("https://api[.]reeflat[.]cn/api/reeflat/checkout/launch#[A-Za-z0-9_-]{43}") ? issued : null;
        order = id;
        deadline = until;
    }

    synchronized String consume(String id, long now) {
        String link = payment;
        payment = null;
        if (link == null || !id.equals(order) || now >= deadline) throw new IllegalArgumentException();
        return link;
    }

    synchronized boolean claim(String id) {
        if (!id.matches("[0-9a-f]{64}") || !claimed.add(id)) return false;
        if (claimed.size() > 64) claimed.remove(claimed.iterator().next());
        return true;
    }

    void remember(String issued) {
        scan = issued != null && issued.startsWith("https://open.weixin.qq.com/connect/qrconnect?") ? issued : null;
    }

    String authorize(String uri) {
        if (!uri.equals(scan)) throw new IllegalArgumentException();
        return uri;
    }

    static String link(String key) {
        String repository = "https://github.com/Glaube-TY/Reeflat";
        return switch (key) {
            case "repository" -> repository;
            case "releases", "issues" -> repository + "/" + key;
            default -> throw new IllegalArgumentException();
        };
    }

    static boolean archive(String name) {
        return name != null && name.length() <= 255 && name.toLowerCase(Locale.ROOT).endsWith(".zip")
            && name.indexOf('/') < 0 && name.indexOf('\\') < 0 && name.chars().noneMatch(Character::isISOControl);
    }

    static void copy(InputStream input, OutputStream output, long expected, BooleanSupplier live) throws IOException {
        if (expected == 0 || expected < -1) throw new IOException();
        byte[] chunk = new byte[256 << 10];
        long written = 0;
        for (int count; (count = input.read(chunk)) != -1;) {
            if (count <= 0 || count > chunk.length || count > Long.MAX_VALUE - written
                || expected >= 0 && count > expected - written || !live.getAsBoolean()) throw new IOException();
            written += count;
            output.write(chunk, 0, count);
        }
        if (written == 0 || expected > 0 && written != expected || !live.getAsBoolean()) throw new IOException();
    }
}
