package app.reeflat.mobile;

import com.google.gson.Strictness;
import com.google.gson.stream.JsonReader;
import com.google.gson.stream.JsonToken;
import java.io.IOException;
import java.io.StringReader;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

final class ReleaseJson {
    static JSONObject parse(String source) throws IOException, JSONException {
        if (source.length() > 65536 || source.getBytes(StandardCharsets.UTF_8).length > 65536
            || source.startsWith("\uFEFF")) throw new IOException();
        try (JsonReader reader = new JsonReader(new StringReader(source))) {
            reader.setStrictness(Strictness.STRICT);
            Object value = read(reader, 0);
            if (!(value instanceof JSONObject result) || reader.peek() != JsonToken.END_DOCUMENT) throw new IOException();
            return result;
        }
    }

    static void checkFeatures(JSONObject payload, JSONObject product, JSONObject windows) throws IOException, JSONException {
        if (payload.has("requiredFeatures")) throw new IOException("misplaced requiredFeatures");
        boolean keyed = false;
        if (product.has("requiredFeatures")) {
            JSONArray list = product.optJSONArray("requiredFeatures");
            if (list == null || list.length() > 32) throw new IOException("upgrade_required");
            for (int i=0; i<list.length(); i++) {
                if (keyed || !"windows-key-id@1".equals(list.get(i))) throw new IOException("upgrade_required");
                keyed = true;
            }
        }
        for (var it=windows.keys(); it.hasNext();) {
            String key=it.next();
            switch(key.toLowerCase(java.util.Locale.ROOT)) {
                case "signature", "signatures", "keyid", "publickey", "algorithm", "purpose", "generation" -> {
                    if (!"signature".equals(key) && !"keyId".equals(key)) throw new IOException("ambiguous signature");
                }
                default -> { }
            }
        }
        if (windows.has("keyId") != keyed || keyed && (!(windows.opt("keyId") instanceof String id) || !id.matches("[A-Za-z0-9@+._:-]{1,128}"))) throw new IOException("invalid keyId");
    }
    private static String unicode(String value) throws IOException {
        if (!StandardCharsets.UTF_8.newEncoder().canEncode(value)) throw new IOException();
        return value;
    }

    private static Object read(JsonReader reader, int depth) throws IOException, JSONException {
        if (depth > 64) throw new IOException();
        switch (reader.peek()) {
            case BEGIN_OBJECT:
                JSONObject object = new JSONObject();
                reader.beginObject();
                while (reader.hasNext()) {
                    String name = unicode(reader.nextName());
                    if (object.has(name)) throw new IOException();
                    object.put(name, read(reader, depth + 1));
                }
                reader.endObject();
                return object;
            case BEGIN_ARRAY:
                JSONArray array = new JSONArray();
                reader.beginArray();
                while (reader.hasNext()) array.put(read(reader, depth + 1));
                reader.endArray();
                return array;
            case STRING:
                return unicode(reader.nextString());
            case NUMBER:
                String number = reader.nextString();
                if (number.matches("-?[0-9]+")) {
                    try {
                        return Long.valueOf(number);
                    } catch (NumberFormatException overflow) {
                        throw new IOException(overflow);
                    }
                }
                double decimal = Double.parseDouble(number);
                if (!Double.isFinite(decimal)) throw new IOException();
                return decimal;
            case BOOLEAN:
                return reader.nextBoolean();
            case NULL:
                reader.nextNull();
                return JSONObject.NULL;
            default:
                throw new IOException();
        }
    }
}
