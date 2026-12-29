export interface Point { x: number; y: number }
export interface Extent { width: number; height: number }
export interface Anchor extends Point, Extent {}
export type LayerKind = "modal" | "nonmodal" | "drawer" | "menu" | "submenu" | "popover" | "confirm";
export type Placement = "center" | "page" | "bottom" | "anchor" | "anchor-side" | "cursor" | "sidebar" | "palette" | "drawer";
export type DismissReason = "outside" | "escape" | "programmatic";

export function placeLayer(placement: Placement, viewport: Extent, content: Extent, titlebar: number, anchor?: Anchor, cursor?: Point, offset: Point = { x: 0, y: 0 }) {
  const { width, height } = viewport;
  if(placement==="page")return {x:0,y:titlebar,availableWidth:width,availableHeight:Math.max(0,height-titlebar)};
  if(placement==="drawer")return {x:Math.max(0,width-content.width),y:titlebar,availableWidth:width,availableHeight:Math.max(0,height-titlebar)};
  const pad = placement === "bottom" ? 0 : placement === "center" ? Math.min(24, Math.max(12, Math.round(Math.min(width, Math.max(0, height - titlebar)) * .04))) : 8;
  const top = titlebar + pad, bottom = height - pad;
  let x = (width - content.width) / 2, y = placement === "bottom" ? height - content.height : top + (bottom - top - content.height) / 2;
  let availableHeight = Math.max(0, bottom - top);
  if (placement === "sidebar") { x=8; y=(height-content.height)/2; }
  else if (placement === "palette") {y=titlebar+56;}
  else if (placement === "anchor-side" && cursor) {
    if (cursor.x + pad + content.width <= width - pad) { x = cursor.x + pad; y = cursor.y; }
    else if (cursor.x - pad - content.width >= pad) { x = cursor.x - pad - content.width; y = cursor.y; }
    else {
      const above = cursor.y - pad - top, below = bottom - cursor.y - pad;
      availableHeight = Math.max(0, Math.min(availableHeight, Math.max(above, below)));
      x = cursor.x; y = above > below ? cursor.y - pad - content.height : cursor.y + pad;
    }
  } else if (placement === "cursor" && cursor) { x = cursor.x; y = cursor.y; }
  else if ((placement === "anchor" || placement === "anchor-side") && anchor) {
    if (placement === "anchor-side" && anchor.x + anchor.width + 4 + content.width <= width - pad) { x = anchor.x + anchor.width + 4; y = anchor.y; }
    else if (placement === "anchor-side" && anchor.x - 4 - content.width >= pad) { x = anchor.x - 4 - content.width; y = anchor.y; }
    else { x = anchor.x; y = anchor.y + anchor.height + 4; if (y + content.height > height - pad) y = anchor.y - content.height - 4; }
  }
  return { x: offset.x + Math.max(pad, Math.min(x, width - content.width - pad)), y: offset.y + Math.max(top, Math.min(y, bottom - content.height)), availableWidth: Math.max(0, width - 2 * pad), availableHeight };
}

export interface LayerEntry {
  key: string;
  kind: LayerKind;
  group?: string;
  outside?: boolean;
  escape?: boolean;
  initialFocus?(): void;
  returnFocus?(): void;
  onFailure?(cause: unknown): void;
  beforeClose?(reason: DismissReason): boolean | Promise<boolean>;
}

export function createLayerRegistry(changed: () => void = () => {}, clock: () => number = Date.now) {
  const entries: LayerEntry[] = [];
  const closing = new Set<LayerEntry>();
  let composing = false;
  let gesture: { entry: LayerEntry; pointer: number; point: Point } | undefined;
  let swallowed: { pointer: number; time: number } | undefined;
  const top = () => entries.at(-1);
  let popup: LayerEntry | undefined;
  function childPopup(open: boolean) {
    gesture = undefined;
    popup = open ? top() : undefined;
  }
  async function dismiss(reason: DismissReason) {
    const current = top();
    if (!current || closing.has(current)) return false;
    closing.add(current);
    try {
      if (await current.beforeClose?.(reason) === false || top() !== current) return false;
      if (popup === current) childPopup(false);
      let removed = entries.pop()!;
      if (reason === "outside" && current.group) {
        while (entries.length && top()?.group === current.group) removed = entries.pop()!;
      }
      changed();
      removed.returnFocus?.();
      return true;
    } catch (cause) { current.onFailure?.(cause); return false; } finally { closing.delete(current); }
  }
  return {
    top, dismiss, childPopup,
    snapshot: () => entries.slice(),
    open(entry: LayerEntry) {
      if (entries.some(prior => prior.key === entry.key)) throw new Error("layer_already_registered");
      entries.push(entry); changed();
    },
    isInert(key: string) {
      const position = entries.findIndex(entry => entry.key === key);
      return entries.slice(position + 1).some(entry => entry.kind === "modal" || entry.kind === "confirm");
    },
    composition(active: boolean) { composing = active; },
    escapeKey(repeat: boolean, eventComposing: boolean, keyCode?: number) {
      const current = top();
      if (!current) return false;
      if (popup === current) return true;
      if (!repeat && !composing && !eventComposing && keyCode !== 229 && current.escape !== false) void dismiss("escape");
      return true;
    },
    press(pointer: number, point: Point, inside: boolean) {
      gesture = undefined; swallowed = undefined;
      const entry = top();
      if (!entry || inside || entry === popup) return false;
      gesture = { entry, point, pointer }; return true;
    },
    release(pointer: number, point: Point, inside: boolean) {
      if (!gesture || gesture.pointer !== pointer) return false;
      const prior = gesture; gesture = undefined; swallowed = { pointer, time: clock() };
      if (top() === prior.entry && prior.entry.outside !== false && !inside && Math.hypot(point.x - prior.point.x, point.y - prior.point.y) < 8) void dismiss("outside");
      return true;
    },
    cancelPointer() { gesture = undefined; },
    suppressClick(pointer: number) { return gesture?.pointer === pointer || (swallowed?.pointer === pointer && clock() - swallowed.time < 1000); }
  };
}
