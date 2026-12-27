import { expect, test } from "nsh/test";
import { light, dark } from "./kestrel";
import { icons } from "./icons";
import { layerStack, markdownDocument, markdownSource, sharedDraft } from "./adapters";

test("双模色值、字号、边框与图标", () => {
  expect(Object.keys(icons).length).toBe(128);
  for (const theme of [light, dark]) {
    expect(Object.keys(theme).length).toBe(416);
    expect(theme["focus-color"]).toBe(theme.accent);
    expect(theme["focus-width"]).toBe("1px");
    expect(theme["menu-radius"]).toBe("10px");
    expect(theme["type-size-title"]).toBe("20.533338px");
    expect(theme["editor-bg"]).toBe(theme.surface);
  }
  expect(light["primary-bg"]).toBe("#295ea8");
  expect(dark["primary-bg"]).toBe("#4c84d6");
  expect(dark["border-strong"]).toBe("#ffffff2e");
});

test("源文与跨段 UTF-16 锚点", () => {
  const original = "🌊你好\n\n**正文**\n";
  const snapshot = markdownSource(markdownDocument(original));
  expect(snapshot.text).toBe(original);
  expect([1, 3, 5, 7, 9].map(snapshot.offset)).toEqual([0, 2, 4, 5, 6]);
});

test("有组词事件时暂存更新，提交后保留冲突", () => {
  const draft = sharedDraft("");
  draft.composition(true);
  expect(draft.receive("远端") === undefined).toBe(true);
  draft.input("你好");
  expect(draft.composition(false) === undefined).toBe(true);
  expect(draft.snapshot()).toEqual({ local: "你好", pending: "远端", composing: false });
  draft.receive("你好");
  expect(draft.snapshot().pending === undefined).toBe(true);
});

test("私有候选窗下只在失焦且无本地编辑时替换", () => {
  const draft = sharedDraft("原文");
  draft.focus(true);
  draft.receive("一");
  draft.receive("二");
  expect(draft.snapshot().local).toBe("原文");
  expect(draft.focus(false)).toBe("二");
  draft.focus(true);
  draft.receive("三");
  draft.input("本地");
  expect(draft.focus(false) === undefined).toBe(true);
  expect(draft.snapshot().pending).toBe("三");
});

test("焦点内确认本地正文后，失焦应用最新外部正文", () => {
  const draft = sharedDraft("初始");
  draft.focus(true);
  draft.input("已保存");
  expect(draft.receive("已保存")).toBe(undefined);
  expect(draft.receive("更新一")).toBe(undefined);
  expect(draft.receive("更新二")).toBe(undefined);
  expect(draft.focus(false)).toBe("更新二");
  expect(draft.focus(false)).toBe(undefined);
});

test("延迟回显不能替换后续输入或组合中的正文", () => {
  const draft = sharedDraft("初始");
  draft.focus(true);
  draft.input("一");
  draft.input("二");
  draft.receive("一");
  expect(draft.focus(false)).toBe(undefined);
  draft.receive("二");
  draft.composition(true);
  draft.receive("三");
  expect(draft.snapshot().local).toBe("二");
  expect(draft.composition(false)).toBe("三");
});

test("失焦不能清空撤销后的重做历史", () => {
  const draft = sharedDraft("原文");
  draft.focus(true);
  draft.receive("远端");
  draft.input("原文你好");
  draft.input("原文", true);
  expect(draft.focus(false) === undefined).toBe(true);
  expect(draft.snapshot().pending).toBe("远端");
  draft.input("原文你好");
  expect(draft.snapshot().local).toBe("原文你好");
});

test("只允许关闭最上层", () => {
  const layers = layerStack();
  const trigger = { focus() {} };
  layers.push("dialog", trigger);
  layers.push("mode", trigger);
  expect(layers.close("dialog")).toBe(false);
  expect(layers.close("mode")).toBe(true);
  expect(layers.close("mode")).toBe(false);
  expect(layers.top()?.kind).toBe("dialog");
});

test("保留展示基线、最近提交和焦点内的待采纳快照",()=>{
 const state=sharedDraft("A");
 state.focus(true);state.input("Ax");
 expect(state.submitted()).toBe("Ax");
 state.receive("Ax");state.receive("B");
 expect(state.input("Axy")).toEqual({displayed:"Ax",pending:"B"});
 expect(state.snapshot().local).toBe("Axy");
 state.resolve("B");expect(state.snapshot().pending).toBe(undefined);
});
