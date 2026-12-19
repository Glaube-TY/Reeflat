import { colorScheme, effect, host, mount, platform, Scroll, setColorScheme, signal, Storage, Text, View } from "nsh";
import { Action, applyAccent, invoke, Lab } from "./Lab";
import { Input } from "nsh/base";
import { Bar, Plot, PlotAxis } from "nsh/base/plot";

type Daily = { day: string; minutes: number };
type Reading = Daily & { id: string; title: string };
type Week = { records: Reading[]; days: Daily[] };
type Request = { op: "week"; end: string } | { op: "record"; reading: Reading };

function today() {
  const now = new Date();
  return [now.getFullYear(), String(now.getMonth() + 1).padStart(2, "0"), String(now.getDate()).padStart(2, "0")].join("-");
}

async function exchange(request: Request, token: string): Promise<Week> {
  const body = JSON.stringify(request);
  let response;
  if (platform.os === "web") {
    const result = await fetch("/api/reading", {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + token },
      body
    });
    if (!result.ok) throw new Error("connection");
    response = await result.json();
  } else {
    response = JSON.parse(await host.call<string>("reading", body));
  }
  if (!response.Ok) throw new Error(response.Err);
  return response.Ok;
}

function accessLabel(state:string) {
  const labels:Record<string,string> = {signed_out:"未登录", unavailable:"暂无权益", expired:"已过期", rejected:"未通过验证", verified:"本机验证有效", online_only:"仅在线可用"};
  return labels[state] ?? "状态未知";
}

function App() {
  const windows = platform.os === "windows";
  const state = windows ? host.params : {};
  const safe = state.safe === true;
  const account = state.account as {selfHostedSync:string;officialCloudHub:string} | undefined;
  const maintenanceStatus = signal("");
  const themeFingerprint = signal("");
  async function maintain(command:string) {
    try {
      const reply = JSON.parse(await host.call<string>("reading", "maintenance:" + command));
      if (command === "diagnostics") maintenanceStatus.set("已导出至空间目录 · " + reply);
      if (command.startsWith("theme:")) {
        themeFingerprint.set(reply?.fingerprint ?? "");
        if (reply?.accent) applyAccent(reply.accent);
      }
    } catch { maintenanceStatus.set("操作失败，请检查本机配置"); }
  }
  const page = signal(String(state.page ?? "阅读"));
  const web = platform.os === "web";
  const gate = signal({ open: web, running: false, skip: false, slow: false, cancel: false, phase: "Local" });
  const conflicts = signal<string[]>([]);
  if (state.scheme === "dark" || state.scheme === "light") setColorScheme(state.scheme);
  const week = signal<Week>({ records: [], days: [] });
  const title = signal(String(state.title ?? ""));
  const duration = signal(String(state.duration ?? ""));
  if (windows) {
    effect(() => { if (gate().open) host.post("session",{page:page(),scheme:colorScheme(),title:title(),duration:duration()}); });
    host.on("navigate", value => page.set(String(value)));
  }
  const token = signal("");
  const busy = signal(false);
  const connected = signal(false);
  const message = signal("");
  let pending: Reading | undefined;

  async function send(request: Request) {
    if (busy()) return;
    busy.set(true);
    message.set("");
    try {
      week.set(await exchange(request, token()));
      connected.set(true);
      if (!web) {
        const branches = await invoke<{branch: {entity_id: string; attr_key: string; value: unknown}}[]>({op: "conflicts"}, "");
        conflicts.set(branches.map(({branch}) => {
          const record = week().records.find(row => row.id === branch.entity_id);
          return record && branch.attr_key === "minutes" ? record.title + " · 另一个版本 " + branch.value + " 分钟" : branch.entity_id + " · " + branch.attr_key;
        }));
      }
      if (windows) host.post("ready", page());
      if (request.op === "record") {
        title.set("");
        duration.set("");
        pending = undefined;
      }
    } catch {
      connected.set(false);
      message.set("请求失败，请检查连接后重试");
    } finally {
      busy.set(false);
    }
  }

  function refresh() {
    return send({ op: "week", end: today() });
  }

  function save() {
    const minutes = Number(duration());
    const name = title().trim();
    if (busy()) return;
    if (!name || !/^\d+$/.test(duration()) || minutes < 1 || minutes > 1440) {
      message.set("请填写书名和 1 至 1440 分钟");
      return;
    }
    if (!pending || pending.title !== name || pending.minutes !== minutes) {
      pending = { id: Date.now() + "-" + Math.random().toString(36).slice(2), title: name, day: today(), minutes };
    }
    return send({ op: "record", reading: pending });
  }

  async function adjust(entry: Reading, delta: number) {
    if (busy()) return;
    try {
      await invoke({op:"adjust", id:entry.id, minutes:entry.minutes + delta}, token());
      await refresh();
      if (!web && gate().phase !== "Local") void poll("start");
    } catch { message.set("无法更新阅读时长"); }
  }

  let revision = 0;
  async function poll(command: string) {
    const ticket = ++revision;
    try {
      const state = JSON.parse(await host.call<string>("reading", "sync:" + command));
      if (ticket !== revision) return;
      const first = !gate().open && state.open;
      gate.set(state);
      if (first) void Storage.getItem("accent").then(saved => { if (saved) applyAccent(saved); }).catch(() => {}).then(() => {
        if (windows && !safe) void maintain("theme:");
      });
      if (first || (state.open && !state.running)) void refresh();
      if (state.running) setTimeout(() => { if (revision === ticket) void poll("status"); }, 160);
    } catch { if (ticket === revision) message.set("无法读取同步状态"); }
  }

  async function attach() {
    try {
      const digest = await host.call<string>("attachment", "pick");
      if (digest) {
        message.set("已导入 " + digest.slice(0, 12));
        void poll("status");
      }
    } catch { message.set("导入失败，请选择不超过 64 MiB 的文件"); }
  }

  if (!web) void poll("status");

  return (
    <View class="flex-1 bg-background pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)]">
      {!gate().open && <View class="flex-1 justify-center items-center gap-4">
        <Text class="text-xl font-bold text-foreground">{message() || "正在同步工作台"}</Text>
        {gate().skip && <Action label="跳过，进入本地" press={() => poll("skip")} />}
        {message() !== "" && <Action label="重试" press={() => poll("status")} />}
      </View>}
      {gate().open && <View class="flex-1">
      {gate().slow && <View class="flex-row px-4 pt-3 items-center gap-2">
        <Text class="text-foreground">{gate().phase === "Publishing" ? "正在完成整包发布" : "同步较慢，仍在后台运行"}</Text>
        {gate().cancel && <Action label="取消同步" press={() => poll("cancel")} />}
      </View>}
      <View class="flex-row flex-wrap gap-1 px-3 pt-3">
        {["阅读","表格","卡片","画布","长文","图标","插件"].map(name => (
          <Action label={name} selected={page() === name} press={() => page.set(name)} />
        ))}
        {windows && <Action label={state.desktop ? "返回窗口" : "桌面"} press={() => host.post("desktop", "toggle")} />}
        {windows && <Action label={safe ? "安全模式" : "维护"} selected={page() === "维护"} press={() => page.set("维护")} />}
      </View>
      {windows && page() === "维护" && <Scroll class="flex-1">
        <View class="w-full max-w-[760px] self-center gap-4 p-5">
          <Text class="text-xl font-bold text-foreground">{safe ? "安全模式 · 第三方插件和主题已停用" : "正常模式"}</Text>
          <Action label={safe ? "退出安全模式并正常重启" : "重启进入安全模式"} press={() => maintain(safe ? "restart-normal" : "restart-safe")} />
          <Text class="text-foreground">本地空间与离线导出始终可用</Text>
          <Text class="text-foreground">自托管多设备 · {accessLabel(account?.selfHostedSync ?? "signed_out")}</Text>
          <Text class="text-foreground">官方云端 · {accessLabel(account?.officialCloudHub ?? "signed_out")}</Text>
          <Action label="导出脱敏诊断包" press={() => maintain("diagnostics")} />
          {maintenanceStatus() !== "" && <Text class="text-foreground">{maintenanceStatus()}</Text>}
          {!safe && themeFingerprint() !== "" && <View class="gap-3">
            <Text class="text-foreground">待验证的外部主题 · {themeFingerprint()}</Text>
            <Action label="信任并应用此主题" press={() => maintain("theme:" + themeFingerprint())} />
            <Action label="拒绝" press={() => themeFingerprint.set("")} />
          </View>}
        </View>
      </Scroll>}
      {page() !== "阅读" && page() !== "维护" && <Lab page={page()} token={token()} />}
      {page() === "阅读" && <Scroll class="flex-1">
        <View class="w-full max-w-[760px] self-center gap-4 p-5">
          <View class="flex-row items-center justify-between">
            <Text class="text-2xl font-bold text-foreground">Reeflat</Text>
            <View role="button" testID="theme" onPress={() => setColorScheme(colorScheme() === "dark" ? "light" : "dark")} class="bg-muted px-4 py-3 rounded-full">
              <Text class="text-foreground">{colorScheme() === "dark" ? "浅色模式" : "深色模式"}</Text>
            </View>
          </View>
          <View class="flex-row items-center gap-3">
            <Text class="flex-1 text-muted-foreground">{busy() ? "连接中" : !connected() ? "宿主未连接" : web ? "Hub 已连接" : gate().running ? "后台同步中" : gate().phase === "Completed" ? "同步完成" : gate().phase === "Local" ? "宿主已连接 · 同步未启用" : gate().phase === "Cancelled" ? "同步已取消" : "同步失败"}</Text>
            {!web && !gate().running && gate().phase !== "Local" && <Action label="同步" press={() => poll("start")} />}
            {platform.os === "android" && <Action label="附件" press={attach} />}
            <View role="button" onPress={refresh} class="p-2"><Text class="text-primary font-semibold">{connected() ? "刷新" : "连接"}</Text></View>
          </View>
          {platform.os === "web" && !connected() && <Input masked placeholder="服务访问令牌" accessibilityLabel="服务访问令牌" class="bg-card text-foreground rounded-xl px-3 h-12" onChange={event => token.set(event.value)} />}
          {conflicts().map(branch => <Text class="text-foreground">冲突 · {branch}</Text>)}
          <View class="rounded-2xl bg-card p-4 pb-8 gap-3">
            <View class="flex-row justify-between items-center">
              <Text class="font-semibold text-foreground text-lg">近七天阅读</Text>
              <Text class="text-primary text-xl font-bold">{week().days.reduce((total, day) => total + day.minutes, 0)} 分钟</Text>
            </View>
            <Plot testID="trend" class="h-[142px] w-full" data={week().days} xScale={{ type: "band", maxBandWidth: 36 }} accessibilityLabel="每天阅读分钟数">
              <Bar value="minutes" class="fill-primary" cornerRadii={5} />
              <PlotAxis placement="bottom" format={(_, index) => week().days[index]?.day.slice(5) ?? ""} labelClass="text-muted-foreground" />
            </Plot>
          </View>
          <View class="gap-3 rounded-2xl bg-card p-4">
            <Text class="text-lg font-semibold text-foreground">记录今天的阅读</Text>
            <Input testID="title" value={title()} readonly={busy()} onChange={event => title.set(event.value)} maxLength={160} placeholder="书名" accessibilityLabel="书名" class="h-12 px-3 bg-muted text-foreground rounded-xl" />
            <View class="flex-row gap-3">
              <Input testID="minutes" keyboardType="number-pad" value={duration()} readonly={busy()} onChange={event => duration.set(event.value)} maxLength={4} placeholder="分钟" accessibilityLabel="分钟" class="flex-1 h-12 px-3 bg-muted text-foreground rounded-xl" />
              <View role="button" testID="save" onPress={save} class="bg-primary rounded-xl px-6 h-12 justify-center active:opacity-80">
                <Text class="font-semibold text-primary-foreground">保存记录</Text>
              </View>
            </View>
            {message() !== "" && <Text class="text-destructive">{message()}</Text>}
          </View>
          <Text class="text-lg font-semibold text-foreground">阅读明细</Text>
          {!week().records.length && <Text class="text-muted-foreground">近七天暂无记录</Text>}
          {week().records.map(entry => (
            <View class="flex-row items-center justify-between gap-3 border-b border-border pb-3">
              <View class="flex-1 gap-1">
                <Text class="text-foreground font-medium">{entry.title}</Text>
                <Text class="text-muted-foreground text-sm">{entry.day}</Text>
              </View>
              <Text class="text-foreground">{entry.minutes} 分钟</Text>
              {entry.minutes < 1440 && <Action label="+1" press={() => adjust(entry, 1)} />}
              {entry.minutes <= 1435 && <Action label="+5" press={() => adjust(entry, 5)} />}
            </View>
          ))}
        </View>
      </Scroll>}
      </View>}
    </View>
  );
}

mount(App);
