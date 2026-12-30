package app.reeflat.mobile;

import android.content.ContentResolver;
import android.os.Build;
import android.provider.Settings;

final class DeviceName {
    static String read(ContentResolver resolver) {
        String name = null;
        if (Build.VERSION.SDK_INT >= 25) {
            try {
                name = Settings.Global.getString(resolver, Settings.Global.DEVICE_NAME);
            } catch (SecurityException | IllegalArgumentException unavailable) {
                name = null;
            }
        }
        return suggest(name, Build.MODEL, Build.BRAND);
    }

    static String suggest(String name, String model, String brand) {
        for (String value : new String[]{name, model}) {
            if (value == null) continue;
            String label = value.trim();
            if (!label.isEmpty() && !label.equalsIgnoreCase("unknown")
                    && !label.matches("(?i)(?=[A-Z0-9_-]{6,}$)(?=.*[0-9]{3})[A-Z0-9_-]+")
                    && !label.matches("(?i)android-[a-f0-9]+")) return label;
        }
        if (brand == null || brand.trim().isEmpty() || brand.equalsIgnoreCase("unknown")) return "Android 手机";
        return brand.trim() + " 手机";
    }
}
