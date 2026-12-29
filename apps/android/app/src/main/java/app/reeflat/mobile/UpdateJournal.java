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
        {"platform", "android"}, {"edition", "debug|release"}, {"event", "check|download|install|verify"},
        {"channel", "stable|preview"}, {"source", "none|github|r2"}, {"route", "none|direct|proxy"},
        {"stage", "available|current|empty|ahead|unavailable|ready|handoff|verifying|cancelled|failed|restart_required|incomplete|verified|external_change|safe_mode"},
        {"code", "ok|update_unavailable|upgrade_required|update_download_failed|permission|cancelled|insufficient_storage|update_snapshot_failed|update_installer_unavailable|update_installer_failed|update_drain_timeout|update_shutdown_failed|update_drafts_pending|update_incomplete|safe_mode_manual|safe_mode_automatic"},
        {"elapsedBucket", "<500ms|<2s|<10s|>=10s"}, {"attemptId", "[a-f0-9A-F]{8,16}"}
    };
    private final File marker;
    private JSONObject pending;
    private JSONObject notice;

    private boolean valid(JSONObject record, long now) throws Exception {
        if (record.length() != 7 || !"android".equals(record.get("platform")) || !"handed_off".equals(record.get("stage"))) return false;
        if (!(record.get("attemptId") instanceof String id) || !id.matches("[a-fA-F0-9]{8,16}")) return false;
        if (!(record.get("fromVersion") instanceof String from) || !(record.get("targetVersion") instanceof String target)) return false;
        Object stamp = record.get("handedOffAt");
        if (!(stamp instanceof Long || stamp instanceof Integer)) return false;
        long handedOff = record.getLong("handedOffAt");
        return handedOff > 0 && handedOff <= now && now - handedOff <= RETENTION &&
            ReleaseUpdate.channel(target).equals(record.get("channel")) && ReleaseUpdate.compareVersions(target, from) > 0;
    }

    synchronized void begin(String from, String target, String channel, long now) throws Exception {
        JSONObject record = new JSONObject().put("attemptId", UUID.randomUUID().toString().substring(0, 8))
            .put("platform", "android").put("channel", channel).put("fromVersion", from)
            .put("targetVersion", target).put("handedOffAt", now).put("stage", "handed_off");
        File directory = marker.getParentFile();
        if (!valid(record, now) || directory == null || (!directory.isDirectory() && !directory.mkdirs())) throw new IOException();
        File staged = File.createTempFile("handoff-", ".pending", directory);
        try {
            try (FileOutputStream output = new FileOutputStream(staged)) {
                output.write(record.toString().getBytes(StandardCharsets.UTF_8));
                output.getFD().sync();
            }
            replace.move(staged, marker);
        } finally {
            if (staged.exists()) staged.delete();
        }
    }

    synchronized void readBoot(String actual, String edition, long now) {
        try {
            if (!marker.isFile()) return;
            requireDirectFile(marker);
            byte[] bytes = new byte[1025];
            int length = 0;
            try (FileInputStream input = new FileInputStream(marker)) {
                while (length < bytes.length) {
                    int count = input.read(bytes, length, bytes.length - length);
                    if (count < 0) break;
                    length += count;
                }
            }
            if (length > 1024) throw new IOException();
            String raw = new String(bytes, 0, length, StandardCharsets.UTF_8);
            JSONObject record = new JSONObject(raw);
            if (!valid(record, now) || !raw.replaceAll("[\\r\\n\\t ]", "").equals(record.toString())) throw new IOException();
            pending = record;
            if (!actual.equals(record.get("targetVersion"))) {
                finishBoot(actual, edition, actual.equals(record.get("fromVersion")) ? "incomplete" : "external_change", now);
            }
        } catch (Exception invalid) {
            pending = null;
            marker.delete();
        }
    }

    synchronized boolean bootPending() {
        return pending != null;
    }

    synchronized JSONObject notice() {
        return notice;
    }

    synchronized void finishBoot(String actual, String edition, String outcome, long now) {
        if (pending == null || !outcome.matches("incomplete|external_change|verified|safe_mode_automatic|safe_mode_manual")) return;
        try {
            boolean safe = outcome.startsWith("safe_mode_");
            String code = safe ? outcome : "incomplete".equals(outcome) ? "update_incomplete" : "ok";
            JSONObject row = new JSONObject().put("ts", now).put("attemptId", pending.get("attemptId"))
                .put("event", "verify").put("platform", "android").put("edition", edition)
                .put("channel", pending.get("channel")).put("source", "none").put("route", "none")
                .put("stage", safe ? "safe_mode" : outcome).put("code", code).put("elapsedBucket", "<500ms")
                .put("currentVersion", actual).put("targetVersion", pending.get("targetVersion"));
            access(row, now);
            if (!"external_change".equals(outcome)) {
                notice = new JSONObject().put("outcome", outcome).put("fromVersion", pending.get("fromVersion"))
                    .put("targetVersion", pending.get("targetVersion"));
            }
            pending = null;
            marker.delete();
        } catch (Exception ignored) {}
    }

    private final File current;
    private final File backup;

    interface Replace {
        void move(File source, File destination) throws IOException;
    }
    private final Replace replace;

    UpdateJournal(File directory, Replace replace) {
        this.replace = replace;
        marker = new File(directory, "update-handoff.json");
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

    private static void requireDirectFile(File file) throws IOException {
        File parent = file.getParentFile();
        if (parent == null || !file.getCanonicalFile().equals(new File(parent.getCanonicalFile(), file.getName()))) throw new IOException();
    }

    private static String segment(File file, long now) throws IOException {
        if (!file.isFile()) return "";
        requireDirectFile(file);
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
