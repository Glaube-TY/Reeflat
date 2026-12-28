package app.reeflat.mobile;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.util.AtomicFile;
import android.util.Base64;
import android.util.Log;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.io.File;
import java.io.FileOutputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.Collections;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.regex.Pattern;

final class ReeflatAlarmScheduler {
    private static final String PLAN = "scheduled-alarms.json";
    private static final String POLICY = "alarm-policy.json";
    private static final String DELIVERIES = "delivered-alarms.json";
    private static final String ACTION = BuildConfig.APPLICATION_ID + ".ALARM_DUE";
    private static final long HOUR = 3_600_000L;
    private static final long MAX_DELAY = 6 * HOUR;
    private static final long RECEIPT_AGE = 48 * HOUR;
    private static final long TOKEN_AGE = 600_000L;
    private static final int MAX_SLOTS = 16;
    private static final int MAX_JOBS = 32;
    private static final int MAX_DELIVERIES = 128;
    private static final int MAX_BYTES = 768 * 1024;
    private static final SecureRandom RANDOM = new SecureRandom();
    private static final Pattern HASH = Pattern.compile("[a-f0-9]{64}");
    private static final Pattern TOKEN = Pattern.compile("[A-Za-z0-9_-]{32}");
    private static Object resuming;
    private static Object foreground;
    private static boolean ready;

    static synchronized void resume(Object owner) { resuming = owner; }

    static synchronized void pause(Object owner) {
        if (resuming == owner) resuming = null;
        if (foreground == owner) {
            foreground = null;
            ready = false;
        }
    }

    static synchronized boolean foreground(Object owner) { return ready && foreground == owner; }

    static synchronized void finishHandoff(Object owner, boolean restored) {
        if (foreground != owner) return;
        ready = restored;
        if (!restored) foreground = null;
    }

    static boolean canScheduleExact(Context context) {
        return Build.VERSION.SDK_INT < 31 || context.getSystemService(AlarmManager.class).canScheduleExactAlarms();
    }

    static synchronized String status(Context context) {
        boolean exact = canScheduleExact(context);
        try {
            long freshUntil = read(context, PLAN).optLong("freshUntil");
            return new JSONObject().put("backgroundMode", exact ? "exact" : "inexact")
                .put("exactAlarmState", exact ? "granted" : "denied")
                .put("backgroundPlanExpired", freshUntil > 0 && System.currentTimeMillis() >= freshUntil).toString();
        } catch (IOException | JSONException error) {
            report(error);
            return "{}";
        }
    }

    static synchronized void applyPolicy(Context context, long version, boolean enabled) throws IOException, JSONException {
        JSONObject old = read(context, POLICY);
        if (old.optLong("version") == version && old.optBoolean("enabled") == enabled) return;
        write(context, POLICY, new JSONObject().put("format", 1).put("version", version).put("enabled", enabled));
        if (!enabled || (old.optLong("version") != 0 && old.optLong("version") != version)) clear(context);
    }

    static synchronized boolean publish(Context context, String encoded) {
        try {
            if (encoded.length() > MAX_BYTES) return false;
            JSONObject plan = new JSONObject(encoded), policy = read(context, POLICY);
            long version = plan.getLong("policyVersion"), now = System.currentTimeMillis();
            if (!policy.optBoolean("enabled") || version != policy.optLong("version") ||
                !hash(plan.getString("spaceId")) || !hash(plan.getString("account"))) return false;
            JSONArray candidates = plan.getJSONArray("slots");
            if (candidates.length() > 33) return false;
            JSONObject previous = read(context, PLAN);
            boolean sameScope = scopeMatches(plan, previous);
            if (previous.has("spaceId") && !sameScope) clear(context);
            Map<String, JSONObject> previousSlots = slots(previous);
            Map<String, JSONObject> existing = sameScope && previous.optLong("policyVersion") == version ? previousSlots : Collections.emptyMap();
            Set<String> settled = settledJobs(plan, receipts(context, previous));
            JSONArray next = new JSONArray();
            long confirmed = plan.getLong("freshUntil");
            long freshUntil = sameScope ? previous.optLong("freshUntil") : 0;
            if (confirmed > now && confirmed <= now + 24 * HOUR && (freshUntil <= now || confirmed - freshUntil >= HOUR)) freshUntil = confirmed;
            Set<Integer> requestCodes = new HashSet<>();
            for (int i = 0; i < candidates.length() && next.length() < MAX_SLOTS; i++) {
                JSONObject candidate = candidates.getJSONObject(i);
                String key = candidate.getString("slotKey");
                long at = candidate.getLong("fireAt");
                JSONArray jobs = candidate.getJSONArray("jobs");
                if (!hash(key) || !validJobs(jobs) || at >= now + 48 * HOUR) return false;
                JSONObject retained = existing.get(key);
                if (freshUntil <= now || at > freshUntil || at <= now && (retained == null || now - at >= MAX_DELAY) ||
                    intersects(jobs, settled)) continue;
                if (retained != null) {
                    next.put(retained);
                    requestCodes.add(retained.getInt("requestCode"));
                } else {
                    next.put(new JSONObject().put("slotKey", key).put("fireAt", at).put("count", jobs.length())
                        .put("token", token()).put("jobs", jobs));
                }
            }
            int requestCode = 1000;
            for (int i = 0; i < next.length(); i++) {
                JSONObject slot = next.getJSONObject(i);
                if (slot.has("requestCode")) continue;
                while (requestCodes.contains(requestCode)) requestCode++;
                slot.put("requestCode", requestCode++);
            }
            install(context, previous, new JSONObject().put("format", 1).put("spaceId", plan.getString("spaceId"))
                .put("account", plan.getString("account")).put("enabled", true)
                .put("freshUntil", freshUntil).put("policyVersion", version).put("slots", next));
            return true;
        } catch (IOException | JSONException | RuntimeException error) {
            report(error);
            return false;
        }
    }

    static synchronized boolean claim(Context context, Object owner, String encoded) {
        if (!foreground(owner)) return false;
        try {
            JSONObject plan = read(context, PLAN);
            JSONArray jobs = new JSONArray(encoded);
            if (!validJobs(jobs) || intersects(jobs, settledJobs(plan, receipts(context, plan)))) return false;
            Set<String> claimed = new HashSet<>();
            addJobs(jobs, claimed);
            JSONArray keep = new JSONArray();
            for (JSONObject slot : slots(plan).values()) {
                if (!intersects(slot.getJSONArray("jobs"), claimed)) keep.put(slot);
            }
            if (keep.length() != slots(plan).size()) {
                JSONObject next = new JSONObject(plan.toString()).put("slots", keep);
                install(context, plan, next);
            }
            return true;
        } catch (IOException | JSONException | RuntimeException error) {
            report(error);
            return false;
        }
    }

    static synchronized void clear(Context context) throws IOException, JSONException {
        JSONObject plan = read(context, PLAN);
        if (plan.has("format")) install(context, plan, new JSONObject(plan.toString()).put("slots", new JSONArray()));
        JSONArray deliveries = receipts(context, plan);
        boolean changed = false;
        for (int i = 0; i < deliveries.length(); i++) {
            JSONObject delivery = deliveries.getJSONObject(i);
            if (!delivery.optBoolean("opened")) {
                ReeflatNotifications.cancel(context, delivery.getString("token"));
                delivery.put("opened", true);
                changed = true;
            }
        }
        if (changed) saveReceipts(context, deliveries);
    }

    static synchronized void rearm(Context context) {
        try {
            JSONObject plan = read(context, PLAN);
            long now = System.currentTimeMillis();
            if (!enabled(context, plan) || now >= plan.optLong("freshUntil")) return;
            Set<String> settled = settledJobs(plan, receipts(context, plan));
            for (JSONObject slot : slots(plan).values()) {
                long at = slot.getLong("fireAt");
                if (at > now && at <= plan.getLong("freshUntil") && !intersects(slot.getJSONArray("jobs"), settled)) schedule(context, slot);
            }
        } catch (IOException | JSONException | RuntimeException error) {
            report(error);
        }
    }

    static synchronized void fire(Context context, Intent intent) {
        if (foreground != null || !ACTION.equals(intent.getAction()) || intent.getData() == null) return;
        try {
            JSONObject plan = read(context, PLAN);
            long now = System.currentTimeMillis();
            String key = intent.getData().getSchemeSpecificPart();
            JSONObject slot = slots(plan).get(key);
            if (slot == null || !enabled(context, plan) || now >= plan.optLong("freshUntil")) return;
            long fireAt = slot.getLong("fireAt");
            if (now < fireAt || now - fireAt >= MAX_DELAY) return;
            JSONArray jobs = slot.getJSONArray("jobs");
            JSONArray recorded = receipts(context, plan);
            if (!validJobs(jobs) || intersects(jobs, settledJobs(plan, recorded))) return;
            JSONArray deliveries = new JSONArray();
            for (int i = 0; i < recorded.length(); i++) {
                JSONObject item = recorded.getJSONObject(i);
                if (now - item.getLong("deliveredAt") < RECEIPT_AGE) deliveries.put(item);
            }
            if (deliveries.length() >= MAX_DELIVERIES) return;
            JSONObject delivery = new JSONObject().put("spaceId", plan.getString("spaceId")).put("account", plan.getString("account"))
                .put("policyVersion", plan.getLong("policyVersion")).put("token", slot.getString("token"))
                .put("slotKey", key).put("deliveredAt", now).put("jobs", jobs).put("outcome", "unknown");
            deliveries.put(delivery);
            saveReceipts(context, deliveries);
            String outcome = ReeflatNotifications.permission(context).equals("granted")
                ? ReeflatNotifications.post(context, slot.getString("token"), jobs.length(), "Reeflat") : "permission-denied";
            delivery.put("outcome", outcome);
            saveReceipts(context, deliveries);
        } catch (IOException | JSONException | RuntimeException error) {
            report(error);
        }
    }

    private static final Map<String, Long> pending = new java.util.LinkedHashMap<>();

    static synchronized void activate(String token) {
        if (pending.size() >= MAX_DELIVERIES && !pending.containsKey(token)) pending.remove(pending.keySet().iterator().next());
        pending.putIfAbsent(token, android.os.SystemClock.elapsedRealtime() + TOKEN_AGE);
    }

    static synchronized String[] activations() {
        long now = android.os.SystemClock.elapsedRealtime();
        pending.values().removeIf(deadline -> deadline <= now);
        return pending.keySet().toArray(new String[0]);
    }

    static synchronized boolean received(String token) {
        return pending.remove(token) != null;
    }

    static synchronized void markOpened(Context context, String token) throws IOException, JSONException {
        JSONArray records = receipts(context, read(context, PLAN));
        for (int i = 0; i < records.length(); i++) {
            JSONObject record = records.getJSONObject(i);
            if (!token.equals(record.optString("token"))) continue;
            record.put("opened", true);
            saveReceipts(context, records);
            return;
        }
    }

    static synchronized String handoff(Context context, Object owner) throws IOException, JSONException {
        long now = System.currentTimeMillis();
        JSONObject plan = read(context, PLAN);
        JSONArray records = receipts(context, plan);
        JSONArray result = new JSONArray();
        for (int i = 0; i < records.length(); i++) {
            JSONObject record = records.getJSONObject(i);
            if (now - record.getLong("deliveredAt") >= RECEIPT_AGE) continue;
            JSONObject delivery = new JSONObject(record.toString());
            delivery.remove("opened");
            delivery.remove("slotKey");
            if (record.optBoolean("opened") || now - record.getLong("deliveredAt") >= TOKEN_AGE) delivery.remove("token");
            result.put(delivery);
        }
        if (owner != null && resuming == owner && foreground != owner) {
            foreground = owner;
            ready = false;
        }
        return new JSONObject().put("records", result).toString();
    }

    static synchronized void acknowledge(Context context, long observedAt) throws IOException, JSONException {
        JSONObject plan = read(context, PLAN);
        JSONArray records = receipts(context, plan);
        JSONArray retained = new JSONArray();
        Set<String> reconciled = new HashSet<>();
        for (int i = 0; i < records.length(); i++) {
            JSONObject record = records.getJSONObject(i);
            if (record.getLong("deliveredAt") > observedAt - TOKEN_AGE) retained.put(record);
            else if (scopeMatches(plan, record)) reconciled.add(record.getString("slotKey"));
        }
        if (retained.length() == records.length()) return;
        JSONArray future = new JSONArray();
        for (JSONObject slot : slots(plan).values()) {
            if (!reconciled.contains(slot.getString("slotKey"))) future.put(slot);
        }
        if (!reconciled.isEmpty()) install(context, plan, new JSONObject(plan.toString()).put("slots", future));
        saveReceipts(context, retained);
    }

    private static boolean enabled(Context context, JSONObject plan) throws IOException, JSONException {
        JSONObject policy = read(context, POLICY);
        return plan.optBoolean("enabled") && policy.optBoolean("enabled") &&
            plan.getLong("policyVersion") == policy.optLong("version");
    }

    private static boolean scopeMatches(JSONObject left, JSONObject right) {
        return left.optString("spaceId").equals(right.optString("spaceId")) && left.optString("account").equals(right.optString("account"));
    }

    private static Map<String, JSONObject> slots(JSONObject plan) throws JSONException {
        Map<String, JSONObject> result = new java.util.LinkedHashMap<>();
        JSONArray slots = plan.optJSONArray("slots");
        if (slots == null) return result;
        if (slots.length() > MAX_SLOTS) throw new JSONException("Too many alarm slots");
        for (int i = 0; i < slots.length(); i++) {
            JSONObject slot = slots.getJSONObject(i);
            result.put(slot.getString("slotKey"), slot);
        }
        return result;
    }

    private static void install(Context context, JSONObject previous, JSONObject next) throws IOException, JSONException {
        Map<String, JSONObject> oldSlots = slots(previous), newSlots = slots(next);
        boolean changed = !oldSlots.keySet().equals(newSlots.keySet());
        long generation = previous.optLong("planGeneration") + (changed ? 1 : 0);
        next.put("planGeneration", Math.max(1, generation));
        if (!next.toString().equals(previous.toString())) write(context, PLAN, next);
        for (JSONObject old : oldSlots.values()) {
            if (!newSlots.containsKey(old.getString("slotKey"))) {
                PendingIntent alarm = pending(context, old, PendingIntent.FLAG_NO_CREATE);
                if (alarm != null) {
                    context.getSystemService(AlarmManager.class).cancel(alarm);
                    alarm.cancel();
                }
            }
        }
        for (JSONObject slot : newSlots.values()) {
            if (!oldSlots.containsKey(slot.getString("slotKey"))) schedule(context, slot);
        }
    }

    private static PendingIntent pending(Context context, JSONObject slot, int flags) throws JSONException {
        Intent intent = new Intent(context, ReeflatAlarmReceiver.class).setAction(ACTION)
            .setData(Uri.fromParts("reeflat-alarm", slot.getString("slotKey"), null));
        return PendingIntent.getBroadcast(context, slot.getInt("requestCode"), intent, flags | PendingIntent.FLAG_IMMUTABLE);
    }

    private static void schedule(Context context, JSONObject slot) throws JSONException {
        AlarmManager manager = context.getSystemService(AlarmManager.class);
        PendingIntent alarm = pending(context, slot, PendingIntent.FLAG_UPDATE_CURRENT);
        long at = slot.getLong("fireAt");
        if (canScheduleExact(context)) {
            try {
                manager.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, alarm);
                return;
            } catch (SecurityException ignored) {
                if (canScheduleExact(context)) throw ignored;
            }
        }
        manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, alarm);
    }

    private static JSONArray receipts(Context context, JSONObject plan) throws JSONException {
        try {
            JSONObject document = read(context, DELIVERIES);
            JSONArray records = document.has("format") ? document.getJSONArray("records") : new JSONArray();
            if (records.length() > MAX_DELIVERIES) throw new JSONException("Too many alarm deliveries");
            for (int i = 0; i < records.length(); i++) {
                JSONObject record = records.getJSONObject(i);
                if (!hash(record.getString("slotKey")) || !hash(record.getString("spaceId")) || !hash(record.getString("account")) ||
                    !validJobs(record.getJSONArray("jobs")) || !validToken(record.getString("token")) || record.getLong("policyVersion") < 1 ||
                    record.getLong("deliveredAt") < 1 || !validOutcome(record.getString("outcome"))) {
                    throw new JSONException("Invalid alarm delivery");
                }
            }
            return records;
        } catch (IOException | JSONException error) {
            report(error);
            JSONArray unknown = new JSONArray();
            long now = System.currentTimeMillis();
            for (JSONObject slot : slots(plan).values()) {
                long at = slot.getLong("fireAt");
                if (at > now) continue;
                unknown.put(new JSONObject().put("spaceId", plan.getString("spaceId")).put("account", plan.getString("account"))
                    .put("policyVersion", plan.getLong("policyVersion")).put("token", slot.getString("token"))
                    .put("slotKey", slot.getString("slotKey")).put("deliveredAt", at).put("jobs", slot.getJSONArray("jobs"))
                    .put("outcome", "unknown"));
            }
            return unknown;
        }
    }

    private static void saveReceipts(Context context, JSONArray records) throws IOException, JSONException {
        write(context, DELIVERIES, new JSONObject().put("format", 1).put("records", records));
    }

    private static Set<String> settledJobs(JSONObject plan, JSONArray deliveries) throws JSONException {
        Set<String> result = new HashSet<>();
        for (int i = 0; i < deliveries.length(); i++) {
            JSONObject delivery = deliveries.getJSONObject(i);
            if (scopeMatches(plan, delivery)) addJobs(delivery.getJSONArray("jobs"), result);
        }
        return result;
    }

    private static void addJobs(JSONArray jobs, Set<String> into) throws JSONException {
        for (int i = 0; i < jobs.length(); i++) into.add(jobs.getJSONObject(i).getString("jobId"));
    }

    private static boolean intersects(JSONArray jobs, Set<String> keys) throws JSONException {
        for (int i = 0; i < jobs.length(); i++) {
            if (keys.contains(jobs.getJSONObject(i).getString("jobId"))) return true;
        }
        return false;
    }

    private static boolean validJobs(JSONArray jobs) throws JSONException {
        if (jobs.length() < 1 || jobs.length() > MAX_JOBS) return false;
        for (int i = 0; i < jobs.length(); i++) {
            JSONObject job = jobs.getJSONObject(i);
            if (job.length() != 2 || !hash(job.getString("jobId")) || !hash(job.getString("state"))) return false;
        }
        return true;
    }

    private static boolean validOutcome(String value) {
        return "unknown".equals(value) || "accepted".equals(value) || "permission-denied".equals(value) || "failed".equals(value);
    }

    private static boolean hash(String value) { return HASH.matcher(value).matches(); }
    private static boolean validToken(String value) { return TOKEN.matcher(value).matches(); }

    private static String token() {
        byte[] bytes = new byte[24];
        RANDOM.nextBytes(bytes);
        return Base64.encodeToString(bytes, Base64.URL_SAFE | Base64.NO_WRAP | Base64.NO_PADDING);
    }

    private static JSONObject read(Context context, String name) throws IOException, JSONException {
        AtomicFile file = new AtomicFile(new File(context.getFilesDir(), name));
        try (var input = file.openRead()) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] chunk = new byte[4096];
            for (int count; (count = input.read(chunk)) != -1;) {
                if (bytes.size() + count > MAX_BYTES) throw new IOException("Alarm state is too large");
                bytes.write(chunk, 0, count);
            }
            JSONObject document = new JSONObject(new String(bytes.toByteArray(), StandardCharsets.UTF_8));
            if (document.getInt("format") != 1) throw new JSONException("Unsupported alarm state");
            return document;
        } catch (java.io.FileNotFoundException absent) {
            if (file.getBaseFile().exists()) throw absent;
            return new JSONObject();
        }
    }

    private static void write(Context context, String name, JSONObject document) throws IOException {
        byte[] bytes = document.toString().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > MAX_BYTES) throw new IOException("Alarm state is too large");
        AtomicFile file = new AtomicFile(new File(context.getFilesDir(), name));
        FileOutputStream output = file.startWrite();
        try {
            output.write(bytes);
            output.getFD().sync();
            file.finishWrite(output);
        } catch (IOException error) {
            file.failWrite(output);
            throw error;
        }
    }

    static void report(Exception error) {
        Log.w("ReeflatAlarms", "Alarm state could not be confirmed", error);
    }
}
