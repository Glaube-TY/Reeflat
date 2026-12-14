package app.reeflat.mobile;

import org.json.JSONObject;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.UUID;

final class UpdateJournal {
    private static final int LIMIT = 65536;
    private static final long RETENTION = 14L * 86400000;
    private static final String[][] FIELDS = {
        {"platform", "android"}, {"edition", "debug|release"}, {"event", "check|download|install"},
        {"channel", "stable|preview"}, {"source", "none|github|r2"}, {"route", "none|direct|proxy"},
        {"stage", "available|current|empty|ahead|unavailable|ready|handoff|verifying|cancelled|failed|restart_required"},
        {"code", "ok|update_unavailable|update_download_failed|permission|cancelled|insufficient_storage|update_snapshot_failed|update_drain_timeout|update_shutdown_failed|update_drafts_pending"},
        {"elapsedBucket", "<500ms|<2s|<10s|>=10s"}, {"attemptId", "[a-f0-9A-F]{8,16}"}
    };
    private final File current;
    private final File backup;

    interface Replace {
        void move(File source, File destination) throws IOException;
    }
    private final Replace replace;

    UpdateJournal(File directory, Replace replace) {
        this.replace = replace;
        current = new File(directory, "update-diagnostics.jsonl");
        backup = new File(directory, "update-diagnostics.jsonl.1");
    }

    void finish(String event, String version, JSONObject state, long elapsed) {
        try {
            JSONObject route = state.optJSONObject("diagnostic");
            JSONObject row = new JSONObject().put("ts", System.currentTimeMillis()).put("event", event)
                .put("attemptId", UUID.randomUUID().toString().substring(0, 8)).put("platform", "android")
                .put("edition", state.getString("edition")).put("channel", state.getString("channel"))
                .put("currentVersion", version).put("stage", state.getString("phase")).put("code", state.optString("code", "ok"))
                .put("elapsedBucket", elapsed < 500 ? "<500ms" : elapsed < 2000 ? "<2s" : elapsed < 10000 ? "<10s" : ">=10s");
            for (String key : new String[]{"source","route"}) {
                String value = route == null ? "" : route.optString(key);
                if ("source".equals(key) && state.optJSONObject("offer") != null) {
                    value = state.getJSONObject("offer").optString("source", value);
                }
                row.put(key, value.isEmpty() ? "none" : value);
            }
            if (state.optJSONObject("offer") != null) row.put("targetVersion", state.getJSONObject("offer").getString("version"));
            access(row, System.currentTimeMillis());
        } catch (Exception ignored) {}
    }

    private static String encode(JSONObject row, long now) {
        try {
            Object stamp = row.get("ts");
            if (!(stamp instanceof Long || stamp instanceof Integer) || row.getLong("ts") < Math.max(0, now - RETENTION) || row.getLong("ts") > now) return "";
            JSONObject clean = new JSONObject().put("ts", stamp);
            for (String[] field : FIELDS) {
                if (!(row.get(field[0]) instanceof String value) || !value.matches(field[1])) return "";
                clean.put(field[0], value);
            }
            for (String key : new String[]{"currentVersion","targetVersion"}) {
                if (!row.has(key)) continue;
                String version = row.getString(key);
                ReleaseUpdate.channel(version);
                clean.put(key, version);
            }
            if (clean.length() != row.length()) return "";
            String line = clean + "\n";
            return line.getBytes(StandardCharsets.UTF_8).length <= 512 ? line : "";
        } catch (Exception invalid) {
            return "";
        }
    }

    private static String segment(File file, long now) throws IOException {
        if (!file.isFile()) return "";
        File parent = file.getParentFile();
        if (parent == null || !file.getCanonicalFile().equals(new File(parent.getCanonicalFile(), file.getName()))) throw new IOException();
        byte[] bytes = new byte[LIMIT + 1];
        int length = 0;
        try (FileInputStream input = new FileInputStream(file)) {
            while (length < bytes.length) {
                int count = input.read(bytes, length, bytes.length - length);
                if (count < 0) break;
                length += count;
            }
        }
        String raw = new String(bytes, 0, length, StandardCharsets.UTF_8);
        StringBuilder clean = new StringBuilder();
        if (length <= LIMIT) {
            int start = 0;
            for (int end; (end = raw.indexOf('\n', start)) >= 0; start = end + 1) {
                if (end - start >= 512) continue;
                try {
                    String line = raw.substring(start, end);
                    if (line.getBytes(StandardCharsets.UTF_8).length >= 512) continue;
                    String encoded = encode(new JSONObject(line), now);
                    if (encoded.equals(line + "\n")) clean.append(encoded);
                } catch (Exception invalid) {}
            }
        }
        if (!raw.contentEquals(clean)) {
            try (FileOutputStream output = new FileOutputStream(file)) {
                output.write(clean.toString().getBytes(StandardCharsets.UTF_8));
            }
        }
        return clean.toString();
    }

    synchronized String access(JSONObject row, long now) {
        try {
            File directory = current.getParentFile();
            if (directory == null || (!directory.isDirectory() && !directory.mkdirs())) return "";
            String older = segment(backup, now);
            String recent = segment(current, now);
            if (row == null) {
                ArrayDeque<String> lines = new ArrayDeque<>();
                for (String line : (older + recent).split("\n")) {
                    if (lines.size() == 8) lines.removeFirst();
                    lines.add(line);
                }
                return joinLines(lines);
            }
            byte[] line = encode(row, now).getBytes(StandardCharsets.UTF_8);
            if (line.length == 0) return "";
            if (current.length() + line.length > LIMIT) replace.move(current, backup);
            try (FileOutputStream output = new FileOutputStream(current, true)) {
                output.write(line);
            }
        } catch (IOException | SecurityException ignored) {}
        return "";
    }

    private static String joinLines(ArrayDeque<String> lines) {
        StringBuilder text = new StringBuilder();
        for (String line : lines) {
            if (text.length() > 0) text.append('\n');
            text.append(line);
        }
        return text.toString();
    }
}
