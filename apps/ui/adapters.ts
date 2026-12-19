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
  function offset(position: number) {
    let start = 1;
    let previous = 0;
    for (const line of lines) {
      if (position <= start + line.length) return previous + Math.max(0, position - start);
      start += line.length + 2;
      previous += line.length + 1;
    }
    return Math.max(0, previous - 1);
  }
  return { text: lines.join("\n"), offset };
}

export function sharedDraft(source: string) {
  let base = source;
  let local = source;
  let pending: string | undefined;
  let composing = false;
  let focused = false;
  let canRedo = false;
  function settle() {
    if (focused || composing || pending === undefined) return;
    if ((canRedo || local !== base) && local !== pending) return;
    const replacement = local === pending ? undefined : pending;
    base = local = pending;
    pending = undefined;
    return replacement;
  }
  return {
    input(value: string, redoAvailable = false) { local = value; canRedo = redoAvailable; },
    focus(active: boolean) { focused = active; return settle(); },
    composition(active: boolean) { composing = active; return settle(); },
    receive(value: string) { pending = value; return settle(); },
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
