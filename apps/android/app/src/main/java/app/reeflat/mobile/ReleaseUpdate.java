package app.reeflat.mobile;

import java.net.URI;

final class ReleaseUpdate {
    static final String RELEASES = "https://github.com/Glaube-TY/Reeflat/releases";
    static final String MIRROR = "https://dl.reeflat.cn/releases";
    static final long MAX_APK = 256L * 1024 * 1024;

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
        if (!version.matches("(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})")) {
            throw new IllegalArgumentException("update_unavailable");
        }
        String[] parts = version.split("\\.");
        return new int[]{Integer.parseInt(parts[0]), Integer.parseInt(parts[1]), Integer.parseInt(parts[2])};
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
