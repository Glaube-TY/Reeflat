package app.reeflat.mobile;
import org.junit.Test;
import app.reeflat.mobile.ReeflatUpdates.Installer;
import java.util.Set;
import static org.junit.Assert.*;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

public class HostTest {
 @Test public void capsuleNavigationIsExact() {
  String frame="{\"operationId\":\"platform.views.invoke\",\"input\":{\"operationId\":\"capsules/open-note\"}}";
  assertTrue(CapsuleNavigation.matches(frame));
  for(String invalid:new String[]{"null","{","{}",frame.replace("invoke","interact"),frame.replace("open-note","open-link"),frame.replace("open-note","open-note "),frame.replace("input","payload")}) {
   assertFalse(CapsuleNavigation.matches(invalid));
  }
 }

 @Test public void navigationRejectsOverlapAndDrainsBeforeHandoff() throws Exception {
  var gate=new CapsuleNavigation();
  var running=new java.util.concurrent.CountDownLatch(1);
  var release=new java.util.concurrent.CompletableFuture<Void>();
  AtomicInteger calls=new AtomicInteger();
  assertTrue(gate.start(()->{running.countDown();release.join();calls.incrementAndGet();}));
  assertTrue(running.await(5,TimeUnit.SECONDS));
  assertFalse(gate.start(calls::incrementAndGet));
  var draining=gate.pause();
  assertFalse(draining.isDone());
  release.complete(null);
  draining.get(5,TimeUnit.SECONDS);
  assertEquals(1,calls.get());
  assertFalse(gate.start(calls::incrementAndGet));
  gate.resume();
  assertTrue(gate.start(calls::incrementAndGet));
  gate.retire().get(5,TimeUnit.SECONDS);
  gate.resume();
  assertFalse(gate.start(calls::incrementAndGet));
  assertEquals(2,calls.get());
 }

 @Test public void attachmentLengths() {
  for (int power : new int[]{31,32,33,53}) {
   for (long delta : new long[]{-1,0,1}) {
    long length = (1L << power) + delta;
    assertEquals(length, Long.parseLong(Attachment.size(length)));
   }
  }
  assertEquals("9223372036854775807",Attachment.size(Long.MAX_VALUE));
  assertNull(Attachment.size(-1));
  assertThrows(IllegalArgumentException.class, () -> Attachment.size(Long.MIN_VALUE));
 }
 @Test public void attachmentBoundaries() {
  for (String name : new String[]{"", "a..b", "a/b", "a:b", "a\\b", "a.", "a ", "prn", "com1.txt", "LPT²", "\u0001"}) {
   assertThrows(IllegalArgumentException.class, () -> Attachment.decode(name,"YQ=="));
  }
  for (String invalid : new String[]{"", "YR==", "YQ", "!!!=", java.util.Base64.getEncoder().encodeToString(new byte[1048577])}) {
   assertThrows(IllegalArgumentException.class, () -> Attachment.decode("a.txt",invalid));
  }
  assertEquals(1,Attachment.decode("文件.txt","YQ==").length);
  assertEquals(1048576,Attachment.decode("文件.txt",java.util.Base64.getEncoder().encodeToString(new byte[1048576])).length);
 }
 @Test public void overlappingActivitiesCloseBeforeReopen() throws Exception {
  AtomicInteger active = new AtomicInteger();
  ReeflatHostCoordinator<Integer> hosts = new ReeflatHostCoordinator<>((elapsed, phase) -> {});
  ReeflatHostCoordinator<Integer>.Lease first = hosts.acquire(active::incrementAndGet, ignored -> active.decrementAndGet());
  assertEquals(1,first.ready.get(5,TimeUnit.SECONDS).intValue());
  ReeflatHostCoordinator<Integer>.Lease next = hosts.acquire(active::incrementAndGet, ignored -> active.decrementAndGet());
  first.retire();
  assertEquals(1,next.ready.get(5,TimeUnit.SECONDS).intValue());
  next.retire();
 }
 @Test public void onlyTrustedConcreteSystemInstallersCanReceiveTheApk() {
  int system=android.content.pm.ApplicationInfo.FLAG_SYSTEM;
  int granted=android.content.pm.PackageManager.PERMISSION_GRANTED;
  var resolver=new Installer("android","com.android.internal.app.ResolverActivity");
  var installer=new Installer("com.miui.packageinstaller","com.miui.packageInstaller.InstallStart");
  var alternative=new Installer("com.android.packageinstaller",".InstallStart");
  assertFalse(resolver.trusted(system,granted));
  assertFalse(new Installer("system",".ResolverActivity").trusted(system,granted));
  assertFalse(new Installer("system",".ChooserActivity").trusted(system,granted));
  assertFalse(installer.trusted(0,granted));
  assertFalse(installer.trusted(system,android.content.pm.PackageManager.PERMISSION_DENIED));
  assertTrue(installer.trusted(system,granted));
  assertNull(Installer.choose(Set.of(),resolver));
  assertEquals(installer,Installer.choose(Set.of(installer),resolver));
  assertEquals(installer,Installer.choose(Set.of(installer),null));
  assertNull(Installer.choose(Set.of(installer,alternative),resolver));
  assertEquals(alternative,Installer.choose(Set.of(installer,alternative),alternative));
 }
 @Test public void returningFromPermissionAndCancellingInstallerAllowRetry() throws Exception {
  AtomicInteger active=new AtomicInteger();
  ReeflatHostCoordinator<Integer> hosts=new ReeflatHostCoordinator<>((elapsed,phase)->{});
  for(int attempt=0;attempt<2;attempt++){
   var lease=hosts.acquire(active::incrementAndGet,ignored->active.decrementAndGet());
   assertEquals(1,lease.ready.get(5,TimeUnit.SECONDS).intValue());
   if(attempt==0){
    assertEquals("permission",lease.prepareInstallation(true,()->"unexpected",()->fail(),()->fail()));
    assertFalse(hosts.paused());
    assertEquals(1,active.get());
   }
   assertEquals("",lease.prepareInstallation(false,()->"",()->fail(),()->assertEquals(1,active.get())));
   assertEquals(0,active.get());
   assertTrue(hosts.resumeAfterUpdate(true));
  }
 }
 @Test public void updateGateReleasesOnFailureAndRequiresSameEdition() throws Exception {
  AtomicInteger open=new AtomicInteger();
  AtomicInteger releases=new AtomicInteger();
  ReeflatHostCoordinator<Integer> hosts=new ReeflatHostCoordinator<>((elapsed,phase)->{});
  var lease=hosts.acquire(open::incrementAndGet, ignored->open.decrementAndGet());
  assertEquals(1,lease.ready.get(5,TimeUnit.SECONDS).intValue());
  assertEquals("permission",lease.prepareInstallation(true,()->"failure",releases::incrementAndGet,()->fail()));
  assertEquals("update_snapshot_failed",lease.prepareInstallation(false,()->"update_snapshot_failed",releases::incrementAndGet,()->fail()));
  assertEquals(1,releases.get());
  assertEquals(1,open.get());
  assertEquals("",lease.prepareInstallation(false,()->"",releases::incrementAndGet,()->assertEquals(1,open.get())));
  assertEquals(0,open.get());
  assertTrue(hosts.paused());
  assertFalse(hosts.resumeAfterUpdate(false));
  assertTrue(hosts.resumeAfterUpdate(true));
  assertFalse(hosts.paused());
 }
 @Test public void updateArtifactBoundsAndOrigin(){
  String version="1.2.3-rc.1";
  String hash="a".repeat(64);
  String url=ReleaseUpdate.assetURL("github",version,hash);
  assertEquals("https://dl.reeflat.cn/releases/"+version+"/"+hash+"/Reeflat_"+version+"_arm64-v8a.apk",ReleaseUpdate.assetURL("r2",version,hash));
  assertEquals("preview",ReleaseUpdate.channel(version));
  assertTrue(ReleaseUpdate.compareVersions("1.2.3",version)>0);
  assertTrue(ReleaseUpdate.validAsset(version,url,268435456L,hash));
  assertFalse(ReleaseUpdate.validAsset(version,url,268435457L,hash));
  assertFalse(ReleaseUpdate.validAsset(version,url+"?x",1,hash));
  assertFalse(ReleaseUpdate.validRedirect(java.net.URI.create("https://example.org/apk")));
 }
 @Test public void onlyReleaseCanInstall() {
  assertEquals(BuildConfig.DEBUG ? "app.reeflat.mobile.dev" : "app.reeflat.mobile",BuildConfig.APPLICATION_ID);
  assertEquals(!BuildConfig.DEBUG,UpdatePolicy.installable());
 }
 @Test public void independentChannelBackoff() {
  UpdatePolicy policy=new UpdatePolicy();
  for(int i=1;i<=6;i++) assertEquals(Math.min(i,4),policy.record("stable",true));
  assertEquals(1,policy.record("preview",true));
  assertEquals(0,policy.record("stable",false));
  assertEquals(268435456L, ReleaseUpdate.MAX_APK);
 }
}
