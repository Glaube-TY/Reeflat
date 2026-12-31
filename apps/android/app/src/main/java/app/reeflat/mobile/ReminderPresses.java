package app.reeflat.mobile;

import java.util.LinkedHashMap;
import java.util.regex.Pattern;

final class ReminderPresses {
    private static final Pattern TOKEN = Pattern.compile("[A-Za-z0-9_-]{32}");
    private static final int CAPACITY = 32;
    private static final long TIMEOUT = 15_000;
    record Press(String id, String token, String action, long deadline) {}
    private final LinkedHashMap<String, Press> waiting = new LinkedHashMap<>();
    private long sequence;
    private Press current;
    private boolean sent;

    static boolean valid(String token) {
        return token != null && TOKEN.matcher(token).matches();
    }

    String offer(String token, String action, long now) {
        if (!valid(token) || !("open".equals(action) || "center".equals(action))) return "invalid";
        waiting.values().removeIf(press -> press.deadline() <= now);
        if (waiting.containsKey(token) || current != null && token.equals(current.token())) return "duplicate";
        if (waiting.size() >= CAPACITY) return "busy";
        waiting.put(token, new Press(Long.toString(++sequence), token, action, now + TIMEOUT));
        return "queued";
    }

    Press begin(long now) {
        if (current != null) return null;
        waiting.values().removeIf(press -> press.deadline() <= now);
        var iterator = waiting.values().iterator();
        if (!iterator.hasNext()) return null;
        current = iterator.next();
        iterator.remove();
        sent = false;
        return current;
    }

    boolean publish(Press press, long now) {
        if (press != current || sent || now >= press.deadline()) return false;
        sent = true;
        return true;
    }

    boolean acknowledge(String id, String status, long now) {
        if (current == null || !sent || !current.id().equals(id) || now >= current.deadline() ||
            !("opened".equals(status) || "rejected".equals(status))) return false;
        current = null;
        return true;
    }

    boolean discard(Press press) {
        if (current != press) return false;
        current = null;
        return true;
    }
}
