package app.reeflat.mobile;

final class ReminderWindow {
    private Object resuming;
    private Object foreground;
    private long started;
    private int sent;

    void resume(Object owner) { resuming = owner; }

    void pause(Object owner) {
        if (resuming == owner) resuming = null;
        if (foreground == owner) foreground = null;
    }

    void ready(Object owner, boolean restored) {
        if (resuming == owner) foreground = restored ? owner : null;
    }

    boolean owns(Object owner) { return owner != null && foreground == owner; }
    boolean active() { return foreground != null; }

    boolean reserve(long elapsed) {
        if (elapsed < started || elapsed - started >= 15000) {
            started = elapsed;
            sent = 0;
        }
        if (sent >= 6) return false;
        sent++;
        return true;
    }

    static boolean canPublish(long now, long at, long freshUntil, boolean retained) {
        return (at > now || retained) && canRearm(now, at, freshUntil);
    }

    static boolean canRearm(long now, long at, long freshUntil) {
        return now < freshUntil && at <= freshUntil && at > now - 6 * 3600000L && at < now + 48 * 3600000L;
    }
}
