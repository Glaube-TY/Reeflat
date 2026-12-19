import { cleanup, host, Image, platform, Scroll, setTheme, signal, Storage, Text, View } from "nsh";
import { DataTable, Editor, Input } from "nsh/base";
import { Bar, Plot } from "nsh/base/plot";
import { icons } from "./icons";

type Panel = { x: number; y: number; zoom: number };
type Layout = { revision: number; panels: Panel[] };
type Page = { start: number; total: number; rows: { id: number; title: string; minutes: number }[] };
type Query = <T>(request: object) => Promise<T>;

export async function invoke<T>(request: object, token: string): Promise<T> {
  const body = JSON.stringify(request);
  const reply = platform.os === "web"
    ? await (await fetch("/api/workbench", { method: "POST", body, headers: { "Content-Type": "application/json", Authorization: "Bearer " + token } })).json()
    : JSON.parse(await host.call<string>("reading", body));
  if (!reply.Ok) throw Error("操作失败");
  return reply.Ok;
}

export function Action(props: { label: string; press: () => void; selected?: boolean }) {
  return <View role="button" class={props.selected ? "bg-primary rounded-lg p-2" : "bg-muted rounded-lg p-2"} onPress={props.press}>
    <Text class={props.selected ? "text-primary-foreground font-semibold" : "text-foreground"}>{props.label}</Text>
  </View>;
}

function Frames() {
  const stats = signal("采样中");
  const frames: number[] = [];
  let last = 0;
  let start = 0;
  function tick(now: number) {
    if (!start) start = now;
    if (last) frames.push(now - last);
    last = now;
    const done = now - start >= 60000 || frames.length >= 18000;
    if (frames.length && (frames.length % 120 === 0 || done)) {
      const sorted = [...frames].sort((a, b) => a - b);
      const p = (value: number) => sorted[Math.ceil(sorted.length * value) - 1].toFixed(1);
      stats.set(frames.length + " 帧 · P95 " + p(.95) + " · P99 " + p(.99) + " ms");
    }
    if (!done) task = requestAnimationFrame(tick);
  }
  let task = requestAnimationFrame(tick);
  cleanup(() => cancelAnimationFrame(task));
  return <Text testID="frames" class="text-sm text-muted-foreground">{stats()}</Text>;
}

function Table(props: { query: Query }) {
  const page = signal<Page>({ start: 0, total: 100000, rows: [] });
  const failed = signal(false);
  const descending = signal(false);
  const filter = signal("");
  let sequence = 0;
  let requested = -1;
  async function load(first: number, reset = false) {
    const start = Math.max(0, Math.floor(first / 128) * 128 - 64);
    if (!reset && requested === start) return;
    requested = start;
    const id = ++sequence;
    try {
      const result = await props.query<Page>({ op: "table", start, descending: descending(), filter: filter() });
      if (sequence !== id) return;
      page.set(result);
      failed.set(false);
    } catch {
      if (sequence === id) { failed.set(true); requested = -1; }
    }
  }
  void load(0);
  return <View class="flex-1 gap-3">
    <View class="flex-row items-center gap-2">
      <Input class="flex-1 h-11 bg-card text-foreground px-3 rounded-lg" placeholder="按编号筛选" testID="filter" keyboardType="number-pad" maxLength={6}
        onChange={event => { filter.set(event.value); void load(0, true); }} />
      <Action label={descending() ? "编号降序" : "编号升序"} press={() => { descending.set(!descending()); void load(0, true); }} />
    </View>
    <Text class="text-foreground">{failed() ? "查询失败" : page().total + " 行 · 从 " + (page().start + 1) + " 载入"}</Text>
    <Frames />
    <DataTable testID="table" class="flex-1 bg-card" columns={[{key:"id",title:"编号",width:80},{key:"title",title:"条目",grow:1},{key:"minutes",title:"分钟",width:80}]}
      rowCount={page().total} dataStart={page().start} data={page().rows} rowHeight={36}
      onVisibleRowsChange={event => { void load(event.range.start); }} />
  </View>;
}

function Cards() {
  const phase = signal(0);
  const timer = setInterval(() => phase.update(value => (value + 1) % 30), 100);
  cleanup(() => clearInterval(timer));
  return <View class="flex-1 gap-2">
    <Frames />
    <Scroll class="flex-1">
      <View class="flex-row flex-wrap gap-2">
        {Array.from({length:20}, (_, index) => (
          <View class="rounded-xl p-3 bg-card gap-1 grow min-w-[138px] w-[45%]">
            <Text class="text-foreground">阅读组 {index + 1}</Text>
            <Plot class="h-20 w-full" xScale={{type:"band"}} data={Array.from({length:7}, (_, day) => ({minutes:(index * 7 + day * 11 + phase()) % 30 + 1}))}>
              <Bar value="minutes" class="fill-primary" cornerRadii={3} />
            </Plot>
          </View>
        ))}
      </View>
    </Scroll>
  </View>;
}

function Board(props: { query: Query }) {
  const layout = signal<Layout>({ revision: 0, panels: [] });
  const status = signal("读取中");
  const loaded = signal(false);
  const bounds = signal({width:4096, height:4096});
  function fit(point: Panel) {
    return {
      x: Math.max(0, Math.min(point.x, Math.floor(bounds().width - point.zoom * 1.38))),
      y: Math.max(0, Math.min(point.y, Math.floor(bounds().height - point.zoom * 1.08))),
      zoom: point.zoom
    };
  }
  let pending = false;
  let drag: { index: number; x: number; y: number; original: Layout; resize: boolean } | undefined;
  props.query<Layout>({ op: "layout" }).then(result => {
    layout.set(result);
    loaded.set(true);
    status.set("");
  }).catch(() => status.set("读取失败"));
  function begin(index: number, x: number, y: number, resize: boolean) {
    if (!pending) drag = {index, x, y, original: layout(), resize};
  }
  function move(x: number, y: number) {
    if (!drag) return;
    const {index, original, resize} = drag;
    const point = fit(original.panels[index]);
    const panels = [...original.panels];
    const dx = Math.round(x - drag.x);
    const dy = Math.round(y - drag.y);
    panels[index] = fit(resize
      ? {...point, zoom: Math.max(50, Math.min(200, point.zoom + dx))}
      : {...point, x: point.x + dx, y: point.y + dy});
    layout.set({...original, panels});
  }
  async function finish(cancel: boolean) {
    if (!drag) return;
    const { original } = drag;
    drag = undefined;
    if (cancel) { layout.set(original); return; }
    if (JSON.stringify(original.panels) === JSON.stringify(layout().panels)) return;
    pending = true;
    try {
      layout.set(await props.query<Layout>({ op: "place", panels: layout().panels }));
      status.set("");
    } catch { layout.set(original); status.set("保存失败"); }
    finally { pending = false; }
  }
  function gesture(index:number, resize:boolean) {
    return {
      onStartShouldSetResponder: () => !pending,
      onResponderGrant: (event: {pageX:number; pageY:number}) => begin(index,event.pageX,event.pageY,resize),
      onResponderMove: (event: {pageX:number; pageY:number}) => move(event.pageX,event.pageY),
      onResponderRelease: () => {void finish(false);},
      onResponderTerminate: () => {void finish(true);}
    };
  }
  return <View class="flex-1 gap-2">
    <Text class="text-foreground">布局修订 {layout().revision} {status()}</Text>
    <View class="flex-1 rounded-xl bg-muted overflow-hidden" onLayout={event => bounds.set(event.bounds.size)}>
      {loaded() && [0,1].map(index => (
        <View class="absolute bg-card rounded-xl" style={{left:fit(layout().panels[index]).x,top:fit(layout().panels[index]).y,width:layout().panels[index].zoom * 1.38,height:layout().panels[index].zoom * 1.08}}>
          <View testID={"panel"+index} class="flex-1 items-center justify-center" {...gesture(index,false)}>
            <Text class="text-foreground">面板 {index+1}</Text>
            <Text class="text-muted-foreground">{layout().panels[index].x}, {layout().panels[index].y}</Text>
          </View>
          <View testID={"resize"+index} class="self-end p-2" {...gesture(index,true)}><Text class="text-primary">↔ {layout().panels[index].zoom}%</Text></View>
        </View>
      ))}
    </View>
  </View>;
}

function Article() {
  const original = "山海之间清风拂书页\n".repeat(10000);
  const length = signal(original.length);
  return <View class="flex-1 gap-2">
    <Text class="text-foreground">{length()} 字符</Text>
    <Editor testID="article" class="flex-1 bg-card text-foreground" defaultValue={original} softWrap onChange={event => length.set(event.value.length)} />
  </View>;
}

export function applyAccent(value: string) {
  if (!/^#[0-9a-f]{6}$/i.test(value)) { setTheme(null); return false; }
  setTheme({cssVars:{light:{primary:value},dark:{primary:value}}});
  return true;
}

function Symbols() {
  const count = signal(0);
  const loaded = new Set<string>();
  const status = signal("");
  let preference = Promise.resolve();
  function save() {
    applyAccent("#5462d8");
    preference = Storage.setItem("accent","#5462d8").catch(() => status.set("保存失败"));
  }
  async function fallback() {
    await preference;
    const saved = await Storage.getItem("accent");
    const rejected = !applyAccent("broken-token");
    status.set(rejected && saved === await Storage.getItem("accent") ? "已回退，偏好未变" : "偏好异常");
  }
  return <View class="flex-1 gap-2">
    <Text class="text-foreground">图标 {count()} / 128</Text>
    <View class="flex-row gap-2">
      <Action label="保存靛蓝" press={save} />
      <Action label="无效主题" press={fallback} />
    </View>
    <Text class="text-primary">{status()}</Text>
    <Scroll class="flex-1"><View class="flex-row flex-wrap gap-2">
      {Object.entries(icons).map(([name,src]) => <Image class="w-8 h-8 bg-white rounded" accessibilityLabel={name} src={src} onLoad={() => count.set(loaded.add(name).size)} />)}
    </View></Scroll>
  </View>;
}

function Extension(props:{token:string}) {
  const pending = signal("");
  const status = signal("");
  let lease = 0;
  cleanup(() => { lease++; host.post("extension", "close"); });
  async function open(fingerprint = "") {
    pending.set("");
    const current = ++lease;
    status.set("加载中");
    try {
      const request = platform.os === "web" ? await (await fetch("/api/extension", { headers: {Authorization:"Bearer "+props.token} })).json() : {};
      if (current !== lease) return;
      const result = await host.call<string | {fingerprint:string}>("extension", fingerprint ? {fingerprint} : request);
      if (current !== lease) return;
      if (typeof result === "string") status.set(result);
      else {
        pending.set(result.fingerprint);
        status.set("核对插件指纹后再信任");
      }
    } catch { if (current === lease) status.set("未安装或验证失败"); }
  }
  return <View class="gap-3">
    <Action label="加载外部插件" press={() => open()} />
    {pending() !== "" && <View class="gap-3">
      <Text class="text-foreground">{pending()}</Text>
      <Action label="信任此版本并加载" press={() => open(pending())} />
      <Action label="拒绝" press={() => { pending.set(""); status.set("已拒绝"); }} />
    </View>}
    <Text class="text-foreground">{status()}</Text>
  </View>;
}

export function Lab(props:{page:string; token:string}) {
  const query:Query = request => invoke(request,props.token);
  return <View class="flex-1 p-4">
    {props.page === "表格" && <Table query={query} />}
    {props.page === "卡片" && <Cards />}
    {props.page === "画布" && <Board query={query} />}
    {props.page === "长文" && <Article />}
    {props.page === "图标" && <Symbols />}
    {props.page === "插件" && <Extension token={props.token} />}
  </View>;
}
