package app.reeflat.mobile;

final class WebViewGate {
    static final int MIN_WEBVIEW_MAJOR = 114;

    static boolean isSupported(String versionName) {
        return parseMajor(versionName) >= MIN_WEBVIEW_MAJOR;
    }

    static int parseMajor(String versionName) {
        if (versionName == null || versionName.isEmpty()) return -1;
        int major = 0;
        for (int index = 0; index < versionName.length(); index++) {
            char digit = versionName.charAt(index);
            if (digit == '.' && index > 0) return major;
            if (digit < '0' || digit > '9' || major > (Integer.MAX_VALUE - (digit - '0')) / 10) return -1;
            major = major * 10 + (digit - '0');
        }
        return major;
    }

    private WebViewGate() {}
}
