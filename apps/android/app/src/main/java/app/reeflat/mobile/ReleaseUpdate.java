package app.reeflat.mobile;

import org.json.JSONObject;
import java.io.IOException;
import java.net.URI;
import java.util.regex.Pattern;

final class ReleaseUpdate {
    static final String RELEASES = "https://github.com/Glaube-TY/Reeflat/releases";
    static final String MIRROR = "https://dl.reeflat.cn/releases";
    static final long MAX_APK = 256L * 1024 * 1024;
    private static final Pattern VERSION = Pattern.compile("(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})(?:-rc\\.([1-9][0-9]{0,8}))?");

    record Offer(String version, String channel, int versionCode, long size, String sha256, String source, boolean preferProxy, String notes, String pubDate) {}

    static Offer verified(JSONObject android, JSONObject diagnostic) throws Exception {
        if (!"available".equals(android.getString("phase"))) return null;
        String version = android.getString("version");
        int code = android.getInt("versionCode");
        if (code <= BuildConfig.VERSION_CODE || android.getInt("minSdk") != 26 ||
            !"arm64-v8a".equals(android.getString("abi")) || !"app.reeflat.mobile".equals(android.getString("packageId"))) throw new IOException();
        return new Offer(version, android.getString("channel"), code, android.getLong("size"),
            android.getString("sha256"), diagnostic.getString("source"), "proxy".equals(diagnostic.opt("route")),
            android.getString("notes"), java.time.Instant.ofEpochMilli(android.getLong("publishedAt")).toString());
    }

    static int compareVersions(String offered, String installed) {
        int[] candidate = versionParts(offered);
        int[] current = versionParts(installed);
        for (int index = 0; index < candidate.length; index++) {
            int difference = Integer.compare(candidate[index], current[index]);
            if (difference != 0) return difference;
        }
        return 0;
    }

    private static int[] versionParts(String version) {
        var match = VERSION.matcher(version);
        if (!match.matches()) {
            throw new IllegalArgumentException("update_unavailable");
        }
        return new int[]{Integer.parseInt(match.group(1)), Integer.parseInt(match.group(2)), Integer.parseInt(match.group(3)),
            match.group(4) == null ? 1000000000 : Integer.parseInt(match.group(4))};
    }

    static String channel(String version) {
        return versionParts(version)[3] == 1000000000 ? "stable" : "preview";
    }

    static String assetURL(String source, String version, String hash) {
        versionParts(version);
        if (!hash.matches("[0-9a-f]{64}")) throw new IllegalArgumentException();
        String base = "r2".equals(source) ? MIRROR + "/" + version + "/" + hash : RELEASES + "/download/v" + version;
        return base + "/Reeflat_" + version + "_arm64-v8a.apk";
    }

    static boolean validAsset(String version, String url, long size, String sha256) {
        return url.equals(assetURL("github", version,sha256))
            && size > 0 && size <= MAX_APK && sha256.matches("[0-9a-f]{64}");
    }

    static boolean validRedirect(URI destination) {
        return "https".equals(destination.getScheme())
            && "release-assets.githubusercontent.com".equals(destination.getHost())
            && destination.getUserInfo() == null && destination.getPort() == -1
            && destination.getFragment() == null;
    }

    static byte[] digest(String expected) {
        byte[] bytes = new byte[32];
        for (int index = 0; index < bytes.length; index++) {
            bytes[index] = (byte) Integer.parseInt(expected.substring(index * 2, index * 2 + 2), 16);
        }
        return bytes;
    }
}
