package app.reeflat.mobile;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.TimeZone;
import org.junit.Test;
import static org.junit.Assert.*;

public class ReminderWindowTest {
    @Test public void everyNotificationConsumesOneTicketAndOneAcknowledgement() {
        var presses = new ReminderPresses();
        String first = "A".repeat(32), second = "_".repeat(32);
        assertEquals("invalid", presses.offer(null, "open", 1));
        assertEquals("invalid", presses.offer("!".repeat(32), "open", 1));
        assertEquals("invalid", presses.offer(first, "read", 1));
        assertEquals("queued", presses.offer(first, "open", 1));
        assertEquals("duplicate", presses.offer(first, "center", 2));
        var body = presses.begin(3);
        assertEquals("open", body.action());
        assertEquals("duplicate", presses.offer(first, "open", 4));
        assertEquals("queued", presses.offer(second, "center", 4));
        assertNull(presses.begin(4));
        assertFalse(presses.acknowledge(body.id(), "opened", 5));
        assertTrue(presses.publish(body, 5));
        assertFalse(presses.publish(body, 6));
        assertFalse(presses.acknowledge(body.id(), "read", 6));
        assertTrue(presses.acknowledge(body.id(), "opened", 7));
        var button = presses.begin(8);
        assertEquals("center", button.action());
        assertFalse(presses.discard(body));
        assertTrue(presses.publish(button, 8));
        assertFalse(presses.acknowledge(body.id(), "opened", 8));
        assertTrue(presses.acknowledge(button.id(), "rejected", 9));
        assertNull(presses.begin(10));
    }

    @Test public void burstsReportBackpressureAndRejectLateDelivery() {
        var presses = new ReminderPresses();
        for (int i = 0; i < 32; i++) {
            assertEquals("queued", presses.offer(String.format(java.util.Locale.ROOT, "%032d", i), "open", 1));
        }
        assertEquals("busy", presses.offer("A".repeat(32), "center", 1));
        var first = presses.begin(100);
        assertFalse(presses.publish(first, 15001));
        assertTrue(presses.discard(first));
        assertNull(presses.begin(15001));
        assertEquals("queued", presses.offer("A".repeat(32), "center", 15002));
        var button = presses.begin(15002);
        assertTrue(presses.publish(button, 15002));
        assertFalse(presses.acknowledge(button.id(), "opened", 30002));
    }

    @Test public void delayedStartupCannotReopenPausedOrDestroyedActivity() {
        var window = new ReminderWindow();
        Object previous = new Object(), current = new Object();
        window.resume(previous);
        window.pause(previous);
        window.ready(previous,true);
        assertFalse(window.active());
        window.resume(current);
        window.ready(previous,true);
        assertFalse(window.owns(previous));
        window.ready(current,true);
        assertTrue(window.owns(current));
        window.pause(previous);
        assertTrue(window.owns(current));
        window.pause(current);
        assertFalse(window.active());
    }

    @Test public void rebootAndTimezoneUseAbsoluteDueTimeAndHonorFreshness() throws Exception {
        long now = 1800000000000L, hour = 3600000L;
        for (String zone : new String[]{"Asia/Shanghai","Europe/Berlin","America/New_York"}) {
            long due = java.time.Instant.ofEpochMilli(now + 47 * hour).atZone(TimeZone.getTimeZone(zone).toZoneId()).toInstant().toEpochMilli();
            assertTrue(ReminderWindow.canRearm(now,due,now+48*hour));
            assertFalse(ReminderWindow.canRearm(now,due,now+24*hour));
        }
        assertTrue(ReminderWindow.canRearm(now,now-hour,now+hour));
        assertFalse(ReminderWindow.canRearm(now,now-6*hour,now+hour));
        assertFalse(ReminderWindow.canRearm(now,now,now));
        assertFalse(ReminderWindow.canRearm(now,now+48*hour,now+48*hour));
        var root = Path.of("src/main/java/app/reeflat/mobile");
        String manifest = Files.readString(Path.of("src/main/AndroidManifest.xml"));
        String receiver = Files.readString(root.resolve("ReeflatAlarmReceiver.java"));
        for (String action : new String[]{"BOOT_COMPLETED","TIMEZONE_CHANGED"}) {
            assertTrue(manifest.contains(action));
            assertTrue(receiver.contains("ACTION_"+action));
        }
        assertTrue(receiver.contains("ReeflatAlarmScheduler.rearm(context)"));
        String channel = Files.readString(root.resolve("ReeflatNotifications.java"));
        assertTrue(channel.contains("return \"permission-denied\""));
        assertTrue(channel.indexOf("!burst.reserve(") < channel.indexOf("!claimAlarms("));
    }

    @Test public void aLateAlarmCanOnlyKeepAnAlreadyRegisteredIntent() {
        long hour = 3_600_000L;
        long now = 20 * hour;
        assertTrue(ReminderWindow.canPublish(now, now + 1, now + hour, false));
        assertTrue(ReminderWindow.canPublish(now, now, now + hour, true));
        assertTrue(ReminderWindow.canPublish(now, now - 30_000, now + hour, true));
        assertFalse(ReminderWindow.canPublish(now, now, now + hour, false));
        assertFalse(ReminderWindow.canPublish(now, now - 1, now + hour, false));
        assertFalse(ReminderWindow.canPublish(now, now - 6 * hour, now + hour, true));
        assertFalse(ReminderWindow.canPublish(now, now - 1, now, true));
    }

    @Test public void burstResumesAfterWindow() {
        var burst = new ReminderWindow();
        for (int i=0;i<6;i++) assertTrue(burst.reserve(20000+i));
        assertFalse(burst.reserve(34999));
        assertTrue(burst.reserve(35000));
    }
}
