package app.reeflat.mobile;

final class MobileAppearance {
    static boolean systemDrawsEdgeToEdge(int sdk, int targetSdk) {
        return sdk >= 35 && targetSdk >= 35;
    }

    static String mode(String preference) {
        return "dark".equals(preference) || "light".equals(preference) ? preference : "system";
    }

    static boolean dark(String mode, boolean systemDark) {
        return "dark".equals(mode) || ("system".equals(mode) && systemDark);
    }

    static int opaqueColor(String rgb) {
        if (rgb.length() != 7 || !rgb.matches("#[0-9a-fA-F]{6}")) throw new IllegalArgumentException();
        return 0xff000000 | Integer.parseInt(rgb.substring(1), 16);
    }

    static boolean darkIcons(float luminance) {
        float adjusted = luminance + 0.05f;
        return adjusted / 0.05f >= 1.05f / adjusted;
    }
}
