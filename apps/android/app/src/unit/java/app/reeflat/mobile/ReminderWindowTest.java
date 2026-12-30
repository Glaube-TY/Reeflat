package app.reeflat.mobile;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.TimeZone;
import org.junit.Test;
import static org.junit.Assert.*;

public class ReminderWindowTest {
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

    @Test public void burstResumesAfterWindow() {
        var burst = new ReminderWindow();
        for (int i=0;i<6;i++) assertTrue(burst.reserve(20000+i));
        assertFalse(burst.reserve(34999));
        assertTrue(burst.reserve(35000));
    }
}
