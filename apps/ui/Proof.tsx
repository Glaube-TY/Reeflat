import { Image, Overlay, inputModality, Text, View, cleanup, host, mount, signal, windowSize, type ViewRef } from "nsh";
import { Dialog, RichEditor, createRichEditor, history, baseKeymap, undo, redo, type RichEditorRef } from "nsh/base";
import { icons } from "./icons";
import { light, dark } from "./kestrel";
import { layerStack, markdownDocument, markdownSource, sharedDraft } from "./adapters";

const metric = (message: string) => host.post("ready", "proof:" + message);
const modes = ["实时预览", "源码模式", "预览模式", "双栏模式"];
const alignments = ["左对齐", "居中对齐", "右对齐", "图片大小"];
const modeIcons = ["reeflat-notes", "reeflat-square-code", "reeflat-eye", "reeflat-split"] as const;

function Specimen() {
  const tokens = signal(light);
  const px = (key: keyof typeof light) => parseFloat(tokens()[key]);
  const gutter = () => windowSize().width <= 480 ? 16 : 24;
  const active = signal("");
  const layers = layerStack();
  const source = "🌊\n" + Array.from({ length: 80 }, (_, index) => "## " + modes[index % 4]).join("\n");
  const draft = sharedDraft(source);
  const editor = createRichEditor({ doc: markdownDocument(source), plugins: [history(), baseKeymap()] });
  const version = signal(0);
  const mode = signal(1);
  const count = signal(Array.from(source).length);
  let field: RichEditorRef;
  let anchor: ViewRef;
  let image: ViewRef;
  let point = { x: 0, y: 0 };
  let scroll = 0;
  const loaded = new Set<string>();
  const atlas = signal(true);
  const focus = () => ({ outlineColor: tokens()["focus-color"], outlineWidth: px("focus-width"), outlineOffset: -px("focus-offset") });
  const ring = (name: string) => active() === name && inputModality() === "keyboard" ? focus() : {};
  function remember(name: string) {
    active.set(name);
    metric("focus " + name + " scroll=" + scroll);
  }
  function push(kind: string, origin: ViewRef) {
    const offset = scroll;
    layers.push(kind, origin, () => {
      field.setScrollOffset({ x: 0, y: offset });
      field.scrollOffset().then(value => metric("return " + kind + " " + offset + "/" + value.y));
    });
    metric("open " + kind);
  }
  function close(kind: string) {
    if (layers.close(kind)) metric("close " + kind);
  }
  function capture() {
    const snapshot = markdownSource(editor.doc);
    draft.input(snapshot.text, editor.redoDepth > 0);
    count.set(Array.from(snapshot.text).length);
    version.set(editor.revision);
    metric("edit delta=" + (snapshot.text.length - source.length) + " undo=" + editor.undoDepth +
      " redo=" + editor.redoDepth + " remote=" + (draft.snapshot().pending !== undefined));
  }
  function selection() {
    const snapshot = markdownSource(editor.doc);
    const { anchor, head } = editor.selection;
    metric("utf16 " + snapshot.offset(anchor ?? 1) + "/" + snapshot.offset(head ?? 1));
  }
  let generation = 0;
  function focusSource(focused: boolean) {
    const current = ++generation;
    if (focused) remember("source");
    else active.set("");
    const replacement = draft.focus(focused);
    if (replacement !== undefined) editor.setContent(markdownDocument(replacement));
    if (!focused) return;
    async function receive() {
      while (generation === current) {
        const append = await host.call<string>("ready", "peer");
        if (generation !== current) return;
        const revision = editor.revision;
        draft.receive(source + append);
        metric("peer " + append.split(" ").pop() + " pending=" + (draft.snapshot().pending !== undefined) +
          " unchanged=" + (revision === editor.revision) + " composing=" + editor.composing);
      }
    }
    void receive().catch(() => metric("peer failed"));
  }
  function compose(composing: boolean) {
    metric("preedit " + composing);
    if (!composing) capture();
    const next = draft.composition(composing);
    if (next !== undefined) editor.setContent(markdownDocument(next));
  }
  function command(reverse: boolean) {
    if (editor.composing) return;
    editor.run(reverse ? redo() : undo());
    field.focus();
    capture();
  }
  function context(position: { x: number; y: number }) {
    point = position;
    push("image", image);
  }
  function disabled(reverse: boolean) {
    version();
    return !(reverse ? editor.redoDepth : editor.undoDepth);
  }
  function tool(name: string, icon: keyof typeof icons, reverse: boolean) {
    return <View role="button" testID={icon} accessibilityLabel={name} disabled={disabled(reverse)}
      onPress={() => command(reverse)} onFocus={() => remember(name)} onBlur={() => active.set("")}
      hoverStyle={{ backgroundColor: tokens()["surface-muted"] }} focusVisibleStyle={focus()}
      class="items-center justify-center" style={{ width: 32, height: px("control-height-sm"),
        borderRadius: px("button-radius"), opacity: disabled(reverse) ? px("disabled-opacity") : 1 }}>
      <Image src={icons[icon]} style={{ width: 18, height: 18, tintColor: tokens()["button-text"] }} />
    </View>;
  }
  function menu(kind: string) {
    const contextMenu = kind === "image";
    const labels = contextMenu ? alignments : modes;
    return <Overlay class="absolute inset-0" onCancel={() => close(kind)}>
      <View class="absolute inset-0" testID="outside" onPress={() => close(kind)} />
      <Overlay anchor={contextMenu ? point : anchor} align={contextMenu ? "start" : "end"} placement="bottom"
        offset={px("space")} margin={8} onCancel={() => close(kind)}
        style={{ width: 168, backgroundColor: tokens()["menu-bg"], padding: px("space"), borderWidth: px("border-width"),
          borderColor: tokens()["menu-border"], borderRadius: px("menu-radius") }}>
        {labels.map((label, index) => <View role="button" accessibilityLabel={label} class="flex-row items-center"
          style={{ height: px("menu-item-height"), paddingHorizontal: 8, gap: 8, borderRadius: px("radius") }}
          hoverStyle={{ backgroundColor: tokens()["menu-hover-bg"] }} focusVisibleStyle={focus()}
          onPress={() => { if (!contextMenu) mode.set(index); close(kind); }}>
          {!contextMenu && <Image src={icons[modeIcons[index]]} style={{ width: 16, height: 16, tintColor: tokens().text }} />}
          <Text class="flex-1" style={{ color: tokens()["menu-text"], fontSize: px("type-font-size") }}>{label}</Text>
          {index === (contextMenu ? 0 : mode()) && <Image src={icons["reeflat-check"]} style={{ width: 16, height: 16, tintColor: tokens().accent }} />}
        </View>)}
      </Overlay>
    </Overlay>;
  }
  const guest = setTimeout(async () => {
    try {
      const isolation = await host.call<string>("extension", "text-tools");
      metric("view " + isolation);
      await new Promise(resolve => setTimeout(resolve, 1200));
      const service = host.call<boolean>("ready", "isolate");
      host.post("extension", "close");
      metric("logic after retire " + await service);
    } catch { metric("isolation failed"); }
  }, 800);
  const alert = setTimeout(() => {
    metric("icons=" + loaded.size);
    atlas.set(false);
    push("preview", anchor);
  }, 3200);
  const switchMode = setTimeout(() => { tokens.set(dark); metric("dark"); }, 11000);
  cleanup(() => { generation++; clearTimeout(guest); clearTimeout(alert); clearTimeout(switchMode); });
  return <View class="flex-1" style={{ backgroundColor: tokens().canvas, padding: 16 }}>
    <View class="flex-1" style={{ backgroundColor: tokens().surface, borderColor: tokens()["border-strong"],
      borderWidth: px("border-width"), borderRadius: px("radius") }}>
      <View class="flex-row items-center justify-end" style={{ gap: px("space"), paddingHorizontal: 12, paddingVertical: 4 }}>
        {tool("撤销", "reeflat-undo", false)}
        {tool("重做", "reeflat-redo", true)}
        <View ref={node => anchor = node} role="button" testID="mode" accessibilityLabel={"编辑模式：" + modes[mode()]}
          class="items-center justify-center" onPress={() => push("mode", anchor)}
          onFocus={() => remember("mode")} onBlur={() => active.set("")}
          onMouseEnter={() => metric("hover mode")} hoverStyle={{ backgroundColor: tokens()["surface-muted"] }}
          focusVisibleStyle={focus()} style={{ width: 32, height: 32, borderRadius: px("radius"), ...ring("mode") }}>
          <Image src={icons[modeIcons[mode()]]} style={{ width: 18, height: 18, tintColor: tokens()["button-text"] }} />
        </View>
      </View>
      <View class="flex-1" style={{ paddingHorizontal: 16 }}>
        <View ref={node => image = node} testID="image" focusable accessibilityLabel="图片排版"
          onContextMenu={event => context(event.pagePosition)} onLongPress={event => context(event.pagePosition)}
          onFocus={() => remember("image")} onBlur={() => active.set("")} style={{ width: 36, height: 36, ...ring("image") }}>
          <Image src={icons["reeflat-image"]} style={{ width: 36, height: 36, tintColor: tokens().accent }} />
        </View>
        <RichEditor class="flex-1" ref={node => field = node} testID="source" editor={editor} accessibilityLabel="Markdown 正文"
          styles={{ root: { backgroundColor: tokens()["editor-bg"], color: tokens()["editor-text"], fontSize: px("editor-font-size"),
            lineHeight: px("editor-font-size") * px("editor-line-height") }, caret: { backgroundColor: tokens().accent } }}
          onFocus={() => focusSource(true)} onBlur={() => focusSource(false)} onChange={capture} onSelectionChange={selection}
          onCompositionChange={event => compose(event.composing)} onScroll={event => scroll = event.offset.y} />
      </View>
      <Text style={{ fontSize: px("type-size-small"), color: tokens()["text-muted"], textAlign: "right", paddingHorizontal: 20, paddingBottom: 4 }}>{count()} 字符</Text>
    </View>
    {atlas() && <View class="absolute flex-row flex-wrap" style={{ top: 120, left: 24, right: 24, backgroundColor: tokens().surface }}>
      {Object.entries(icons).map(([name, src]) => <Image src={src} accessibilityLabel={name}
        style={{ width: 20, height: 20, tintColor: tokens().accent }} onLoad={() => loaded.add(name)} />)}
    </View>}
    {layers.top()?.kind === "mode" && menu("mode")}
    {layers.top()?.kind === "image" && menu("image")}
    {layers.top()?.kind === "preview" && <Dialog class="m-auto" animation="none" role="alertdialog" accessibilityLabel="预览"
      closeOnBackdropPress closeOnEscape backdropStyle={{ backgroundColor: tokens()["dialog-backdrop"] }}
      onOpenChange={event => { if (!event.open) close("preview"); }}
      style={{ backgroundColor: tokens()["dialog-bg"], borderRadius: px("dialog-radius"), width: Math.min(windowSize().width - 32, px("dialog-width")) }}>
      <Text style={{ fontSize: px("type-size-title"), color: tokens().text, fontWeight: "600", paddingHorizontal: gutter(), paddingTop: windowSize().width <= 480 ? 16 : 20, paddingBottom: windowSize().width <= 480 ? 16 : 12 }}>预览</Text>
      <Text style={{ fontSize: px("type-font-size"), color: tokens().text, paddingHorizontal: gutter(), paddingBottom: windowSize().width <= 480 ? 12 : 16 }}>HELLO</Text>
      <View class="items-end" style={{ borderTopWidth: px("border-width"), borderColor: tokens().border, paddingHorizontal: gutter(), paddingTop: 12, paddingBottom: windowSize().width <= 480 ? 12 : 20 }}>
        <View testID="ok" accessibilityLabel="确定" role="button" onPress={() => close("preview")}
          onFocus={() => remember("ok")} focusVisibleStyle={focus()} hoverStyle={{ backgroundColor: tokens()["button-primary-hover-bg"] }}
          class="justify-center" style={{ backgroundColor: tokens()["primary-bg"], borderRadius: px("button-radius"),
            height: px("control-height-lg"), paddingHorizontal: 16 }}>
          <Text style={{ color: tokens()["button-primary-text"], fontSize: px("type-font-size") }}>确定</Text>
        </View>
      </View>
    </Dialog>}
  </View>;
}

mount(Specimen);
