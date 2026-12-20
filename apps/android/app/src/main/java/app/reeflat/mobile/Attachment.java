package app.reeflat.mobile;

import java.util.Base64;

final class Attachment {
    static byte[] decode(String name, String encoded) {
        if (name.isEmpty() || name.length() > 255 || name.contains("..") || name.endsWith(".") || name.endsWith(" ")
            || name.matches("(?s).*[\\\\/:*?\"<>|\\p{Cc}].*")
            || name.matches("(?i)(con|prn|aux|nul|conin\\$|conout\\$|(?:com|lpt)[0-9¹²³]) *(?:\\..*)?")
            || encoded.isEmpty() || encoded.length() > 1398104 || encoded.length() % 4 != 0)
            throw new IllegalArgumentException();
        byte[] bytes = Base64.getDecoder().decode(encoded);
        if (bytes.length == 0 || bytes.length > 1048576 || !Base64.getEncoder().encodeToString(bytes).equals(encoded))
            throw new IllegalArgumentException();
        return bytes;
    }
}
