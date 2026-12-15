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
