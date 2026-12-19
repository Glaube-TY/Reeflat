import { colorScheme, effect, host, mount, platform, Scroll, setColorScheme, signal, Storage, Text, View } from "nsh";
import { Action, applyAccent, Lab } from "./Lab";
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

function App() {
  const windows = platform.os === "windows";
  const state = windows ? host.params : {};
  const page = signal(String(state.page ?? "阅读"));
  void Storage.getItem("accent").then(saved => { if (saved) applyAccent(saved); }).catch(() => {});
  if (state.scheme === "dark" || state.scheme === "light") setColorScheme(state.scheme);
  const week = signal<Week>({ records: [], days: [] });
  const title = signal(String(state.title ?? ""));
  const duration = signal(String(state.duration ?? ""));
  if (windows) {
    effect(() => host.post("session",{page:page(),scheme:colorScheme(),title:title(),duration:duration()}));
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

  if (platform.os !== "web") void refresh();

  return (
    <View class="flex-1 bg-background pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)]">
      <View class="flex-row flex-wrap gap-1 px-3 pt-3">
        {["阅读","表格","卡片","画布","长文","图标","插件"].map(name => (
          <Action label={name} selected={page() === name} press={() => page.set(name)} />
        ))}
        {windows && <Action label={state.desktop ? "返回窗口" : "桌面"} press={() => host.post("desktop", "toggle")} />}
      </View>
      {page() !== "阅读" && <Lab page={page()} token={token()} />}
      {page() === "阅读" && <Scroll class="flex-1">
        <View class="w-full max-w-[760px] self-center gap-4 p-5">
          <View class="flex-row items-center justify-between">
            <Text class="text-2xl font-bold text-foreground">Reeflat</Text>
            <View role="button" testID="theme" onPress={() => setColorScheme(colorScheme() === "dark" ? "light" : "dark")} class="bg-muted px-4 py-3 rounded-full">
              <Text class="text-foreground">{colorScheme() === "dark" ? "浅色模式" : "深色模式"}</Text>
            </View>
          </View>
          <View class="flex-row items-center gap-3">
            <Text class="flex-1 text-muted-foreground">{busy() ? "连接中" : connected() ? "宿主已连接 · 同步未启用" : "宿主未连接"}</Text>
            <View role="button" onPress={refresh} class="p-2"><Text class="text-primary font-semibold">{connected() ? "刷新" : "连接"}</Text></View>
          </View>
          {platform.os === "web" && !connected() && <Input masked placeholder="服务访问令牌" accessibilityLabel="服务访问令牌" class="bg-card text-foreground rounded-xl px-3 h-12" onChange={event => token.set(event.value)} />}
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
            </View>
          ))}
        </View>
      </Scroll>}
    </View>
  );
}

mount(App);
