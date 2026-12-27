import { signal, type ViewRef } from "nsh";
import type { RichNodeJSON } from "nsh/base";

export function markdownDocument(source: string): RichNodeJSON {
  return { type: "doc", content: source.split("\n").map(text =>
    text ? { type: "paragraph", content: [{ type: "text", text }] } : { type: "paragraph" }) };
}

export function markdownSource(doc: RichNodeJSON) {
  const lines = (doc.content ?? []).map(block => {
    if (block.type !== "paragraph") throw Error("Expected source paragraphs");
    return (block.content ?? []).map(span => {
      if (span.type !== "text") throw Error("Expected literal Markdown");
      return span.text ?? "";
    }).join("");
  });
  return markdownIndex(lines.join("\n"));
}

export function sharedDraft(source: string) {
  let base = source;
  let local = source;
  let submitted: string | undefined;
  let pending: string | undefined;
  let composing = false;
  let focused = false;
  let canRedo = false;
  function settle() {
    if (pending === undefined) return;
    if (local !== pending && (focused || composing || canRedo || local !== base)) return;
    const replacement = local === pending ? undefined : pending;
    base = local = pending;
    submitted = undefined;
    pending = undefined;
    return replacement;
  }
  return {
    input(value: string, redoAvailable = false) {
      local = value;
      canRedo = redoAvailable;
      if (pending !== undefined && pending !== value) return {displayed:base, pending};
      if (pending === value) settle();
      submitted = value;
    },
    resolve(value: string) { pending = undefined; base = local = value; submitted = undefined; canRedo = false; },
    submitted: () => submitted,
    focus(active: boolean) { focused = active; return settle(); },
    composition(active: boolean) { composing = active; return settle(); },
    receive(value: string) {
      if (value === submitted && local !== value) {
        base = value;
        submitted = undefined;
        return;
      }
      pending = value;
      return settle();
    },
    snapshot: () => ({ local, pending, composing })
  };
}

export function layerStack() {
  type Layer = { kind: string; origin: Pick<ViewRef, "focus">; restore: () => void };
  const stack = signal<Layer[]>([]);
  const top = () => stack()[stack().length - 1];
  return {
    top,
    push(kind: string, origin: Layer["origin"], restore = () => {}) {
      stack.set([...stack(), { kind, origin, restore }]);
    },
    close(kind: string) {
      const current = top();
      if (!current || current.kind !== kind) return false;
      stack.set(stack().slice(0, -1));
      const underneath = top();
      requestAnimationFrame(() => {
        if (top() !== underneath) return;
        current.origin.focus();
        current.restore();
      });
      return true;
    }
  };
}

export function markdownIndex(text:string) {
  const starts=[0];
  for(let at=text.indexOf("\n");at!==-1;at=text.indexOf("\n",at+1))starts.push(at+1);
  function lineAt(value:number,tree:boolean){
    let low=0,high=starts.length;
    while(low+1<high){
      const middle=(low+high)>>1;
      if(starts[middle]+(tree?middle:0)<=value)low=middle;else high=middle;
    }
    return low;
  }
  function offset(position:number){
    const line=lineAt(position,true);
    return Math.min(text.length,Math.max(starts[line],position-1-line));
  }
  function position(offset:number){
    const bounded=Math.max(0,Math.min(text.length,offset));
    return bounded+1+lineAt(bounded,false);
  }
  return {text,offset,position};
}
