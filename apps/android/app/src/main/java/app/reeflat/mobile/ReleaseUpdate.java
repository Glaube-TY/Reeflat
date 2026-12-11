package app.reeflat.mobile;

import java.net.URI;
import java.util.regex.Pattern;

final class ReleaseUpdate {
    static final String RELEASES = "https://github.com/Glaube-TY/Reeflat/releases";
    static final String MIRROR = "https://dl.reeflat.cn/releases";
    static final long MAX_APK = 256L * 1024 * 1024;
    private static final Pattern VERSION = Pattern.compile("(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})(?:-rc\\.([1-9][0-9]{0,8}))?");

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

    static String assetURL(String source, String version) {
        versionParts(version);
        String base = "r2".equals(source) ? MIRROR : RELEASES + "/download";
        return base + "/v" + version + "/Reeflat_" + version + "_arm64-v8a.apk";
    }

    static boolean validAsset(String version, String url, long size, String sha256) {
        return url.equals(assetURL("github", version))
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
