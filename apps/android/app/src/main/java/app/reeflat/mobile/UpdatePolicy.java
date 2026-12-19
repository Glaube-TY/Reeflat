package app.reeflat.mobile;

import org.json.JSONObject;

final class UpdatePolicy {
    static boolean installable() {
        return !BuildConfig.DEBUG && "app.reeflat.mobile".equals(BuildConfig.APPLICATION_ID);
    }

    private boolean started;
    private final int[] failures = new int[2];

    boolean due(JSONObject preferences, long now) {
        String channel = preferences.optString("channel");
        if (now < preferences.optJSONObject("backoffUntil").optLong(channel, Long.MAX_VALUE)) return false;
        long last = preferences.optJSONObject("lastCheckedAt").optLong(channel, Long.MAX_VALUE);
        return switch (preferences.optString("frequency")) {
            case "startup" -> !started;
            case "daily" -> last == 0 || now - last >= 86400000L;
            case "weekly" -> last == 0 || now - last >= 604800000L;
            default -> false;
        };
    }

    void start() {
        started = true;
    }

    int record(String channel, boolean failed) {
        int index = "stable".equals(channel) ? 0 : 1;
        failures[index] = failed ? Math.min(4, failures[index] + 1) : 0;
        return failures[index];
    }
}
