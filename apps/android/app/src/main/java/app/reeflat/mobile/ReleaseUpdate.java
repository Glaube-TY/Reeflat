package app.reeflat.mobile;

import org.json.JSONException;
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

    private static String text(JSONObject object, String key) throws IOException {
        if (object.opt(key) instanceof String value) return value;
        throw new IOException();
    }

    private static long integer(JSONObject object, String key) throws IOException {
        Object value = object.opt(key);
        if (value instanceof Integer || value instanceof Long) return ((Number) value).longValue();
        throw new IOException();
    }

    private static void checkWindows(JSONObject payload, JSONObject product, String version) throws IOException, JSONException {
        String base = RELEASES + "/download/v" + version + "/Reeflat_" + version + "_x64-";
        JSONObject windows = payload.getJSONObject("platforms").getJSONObject("windows-x86_64");
        ReleaseJson.checkFeatures(payload, product, windows);
        if (!text(windows, "url").equals(base + "setup.exe") || text(windows, "signature").trim().isEmpty()) throw new IOException();
        for (String field : new String[]{"windowsSetup", "windowsPortable"}) {
            JSONObject asset = product.getJSONObject(field);
            long size = integer(asset, "size");
            if (size <= 0 || size > MAX_APK || !text(asset, "sha256").matches("[0-9a-f]{64}")
                || !text(asset, "url").equals(base + (field.equals("windowsSetup") ? "setup.exe" : "portable.zip"))) throw new IOException();
        }
    }

    static Offer parse(String raw, JSONObject diagnostic, String requestedChannel, String packageId,
                       String installedVersion, int installedCode, int sdk, boolean arm64) throws JSONException, IOException {
        JSONObject payload = ReleaseJson.parse(raw);
        JSONObject reeflat = payload.getJSONObject("reeflat");
        String version = text(payload, "version");
        if (!"reeflat-release".equals(text(reeflat, "format")) || integer(reeflat, "schema") != 1
            || !requestedChannel.equals(text(reeflat, "channel")) || !requestedChannel.equals(channel(version))
            || !text(reeflat, "commit").matches("[0-9a-f]{40}")
            || reeflat.has("sourceDirty") && !(reeflat.opt("sourceDirty") instanceof Boolean)) throw new IOException();
        checkWindows(payload, reeflat, version);
        JSONObject android = reeflat.getJSONObject("android");
        int comparison = compareVersions(version, installedVersion);
        long versionCode = integer(android, "versionCode");
        long minSdk = integer(android, "minSdk");
        if (!"app.reeflat.mobile".equals(text(android, "packageId")) || !packageId.equals(text(android, "packageId"))
            || !arm64 || !"arm64-v8a".equals(text(android, "abi")) || minSdk < 24 || minSdk > sdk
            || versionCode <= 0 || versionCode > 2100000000
            || reeflat.has("androidVersionCode") && integer(reeflat, "androidVersionCode") != versionCode
            || comparison < 0 || (comparison == 0 && versionCode != installedCode)) throw new IOException();
        long size = integer(android, "size");
        String sha256 = text(android, "sha256");
        String source = text(diagnostic, "source");
        String notes = payload.has("notes") ? text(payload, "notes") : "";
        String date = payload.has("pub_date") ? text(payload, "pub_date") : "";
        if (notes.getBytes(java.nio.charset.StandardCharsets.UTF_8).length > 16000
            || payload.has("pub_date") && !date.matches("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})")
            || !validAsset(version, text(android, "url"), size, sha256)
            || !("github".equals(source) || "r2".equals(source))) throw new IOException();
        if (comparison == 0) return null;
        if (versionCode <= installedCode) throw new IOException();
        return new Offer(version, requestedChannel, (int) versionCode, size, sha256, source,
            "proxy".equals(diagnostic.opt("route")), notes, date);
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
