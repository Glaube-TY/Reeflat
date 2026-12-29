package app.reeflat.mobile;

import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.SystemClock;
import android.app.Notification;

import org.json.JSONObject;

final class ReeflatNotifications {
    static final String OPEN = BuildConfig.APPLICATION_ID + ".OPEN_NOTIFICATION";
    static final String TOKEN = BuildConfig.APPLICATION_ID + ".notification-token";
    private static final String CHANNEL = "reeflat_reminders";
    private final Context context;
    private final Runnable changeListener;
    private long version;
    private boolean enabled;
    private boolean preview;
    private boolean paused;
    private long burstStarted;
    private int burstCount;

    ReeflatNotifications(Context context, Runnable changeListener) {
        this.context = context.getApplicationContext();
        this.changeListener = changeListener;
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationManager nativeManager = context.getSystemService(NotificationManager.class);
            nativeManager.createNotificationChannel(new NotificationChannel(CHANNEL, chinese(context) ? "提醒通知" : "Reminders", NotificationManager.IMPORTANCE_DEFAULT));
        }
    }

    private static boolean chinese(Context context) {
        return context.getResources().getConfiguration().getLocales().get(0).getLanguage().equals("zh");
    }

    public String providerProxy(String request) throws org.json.JSONException {
        return new AndroidNetworkProxy(context).resolveProxy(new JSONObject(request).getString("target"));
    }

    synchronized void pause(boolean value) { paused = value; }

    synchronized void apply(JSONObject policy) throws java.io.IOException, org.json.JSONException {
        long next = policy.getLong("version");
        if (next >= version) {
            boolean nextEnabled = policy.getBoolean("enabled");
            ReeflatAlarmScheduler.applyPolicy(context, next, nextEnabled);
            version = next;
            enabled = nextEnabled;
            preview = policy.getBoolean("showPreview");
        }
        paused = false;
    }

    synchronized void suspendPolicy() throws java.io.IOException, org.json.JSONException {
        paused = true;
        ReeflatAlarmScheduler.applyPolicy(context, version, false);
    }

    public synchronized String schedule(String encoded) throws java.io.IOException, org.json.JSONException {
        JSONObject request = new JSONObject(encoded);
        JSONObject policy = request.getJSONObject("policy");
        if (version != policy.getLong("version") || paused) apply(policy);
        JSONObject plan = request.optJSONObject("plan");
        if (plan == null) {
            ReeflatAlarmScheduler.clear(context);
            return "accepted";
        }
        return publishAlarms(plan.toString()) ? "accepted" : "failed";
    }

    public boolean publishAlarms(String plan) { return ReeflatAlarmScheduler.publish(context, plan); }

    public void clearAlarms() {
        try { ReeflatAlarmScheduler.clear(context); }
        catch (java.io.IOException | org.json.JSONException | RuntimeException error) { ReeflatAlarmScheduler.report(error); }
    }

    public boolean alarmsForeground() { return ReeflatAlarmScheduler.foreground(this); }

    public boolean claimAlarms(String jobs) { return ReeflatAlarmScheduler.claim(context, this, jobs); }

    public String alarmStatus() { return ReeflatAlarmScheduler.status(context); }

    public void changed() { changeListener.run(); }

    public String permission() { return permission(context); }

    static String permission(Context context) {
        if (!context.getSystemService(NotificationManager.class).areNotificationsEnabled()) return "denied";
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel channel = context.getSystemService(NotificationManager.class).getNotificationChannel(CHANNEL);
            if (channel == null || channel.getImportance() == NotificationManager.IMPORTANCE_NONE) return "channel-disabled";
        }
        return "granted";
    }

    public synchronized String notify(String encoded) {
        if (paused || !enabled) return "paused";
        try {
            JSONObject payload = new JSONObject(encoded);
            if (payload.getLong("version") != version || payload.getBoolean("preview") != preview) return "paused";
            if (!permission().equals("granted")) return "permission-denied";
            if (!claimAlarms(payload.getJSONArray("jobs").toString())) return "paused";
            String token = payload.getString("token");
            int count = payload.getInt("count");
            if (!token.matches("[A-Za-z0-9_-]{32}") || count < 1 || count > 12) return "failed";

            String title = preview ? payload.getJSONObject("title").getString(chinese(context) ? "zh" : "en") : "Reeflat";
            long now = SystemClock.elapsedRealtime();
            if (now - burstStarted >= 15000) {
                burstStarted = now;
                burstCount = 0;
            }
            if (burstCount >= 6) return "paused";
            burstCount++;
            return post(context, token, count, title);
        } catch (SecurityException error) {
            return "permission-denied";
        } catch (Exception error) {
            return "failed";
        }
    }
    static String post(Context context, String token, int count, String title) {
        if (!token.matches("[A-Za-z0-9_-]{32}") || count < 1 || count > 32) return "failed";
        boolean zh = chinese(context);
        String summary = zh ? "有 " + count + " 条到期提醒" : count == 1 ? "One reminder is due" : count + " reminders are due";
        Intent open = new Intent(context, MainActivity.class)
            .setAction(OPEN).setData(Uri.fromParts("reeflat-reminder", token, null))
            .putExtra(TOKEN, token)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent activation = PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder notification = new Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_reeflat).setContentTitle(title).setContentText(summary)
            .setAutoCancel(true).setVisibility(Notification.VISIBILITY_PRIVATE).setContentIntent(activation);
        try {
            context.getSystemService(NotificationManager.class).notify(token, 1, notification.build());
            return "accepted";
        } catch (SecurityException error) {
            return "permission-denied";
        } catch (RuntimeException error) {
            return "unknown";
        }
    }

    static void cancel(Context context, String token) {
        context.getSystemService(NotificationManager.class).cancel(token, 1);
    }

}
