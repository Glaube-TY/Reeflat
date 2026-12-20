import { expect, test } from "nsh/test";
import { createLayerRegistry, placeLayer } from "./layers";
import { preferredLanguage, translate } from "./language";
import { DialogSession, type DialogCall, type Metadata } from "./dialog-session";
import { protectedDraft } from "./dialog-draft";
import { light, dark } from "./kestrel";

test("原版字阶、语言与不同的强调色和主按钮色", () => {
  for (const tokens of [light, dark]) {
    expect(["type-font-size","type-size-small","type-size-label","type-size-heading","type-size-title","type-size-display"].map(name => Math.round(parseFloat(tokens[name as keyof typeof tokens])))).toEqual([14,12,13,16,21,26]);
  }
  expect([light.accent, dark.accent, light["primary-bg"], dark["primary-bg"]]).toEqual(["#245396","#7fb0f2","#295ea8","#4c84d6"]);
  expect(preferredLanguage("system", ["de","en-GB","zh-CN"])).toBe("en");
  expect(preferredLanguage("system", ["de"])).toBe("zh");
  expect(translate("zh", "account.cloudHub")).toBe("官方云中枢");
  expect(translate("en", "__proto__")).toBe("__proto__");
});

test("外按外放、拖出不关、菜单整体关闭且不穿透", async () => {
  let clock = 2000;
  const focused: string[] = [], registry = createLayerRegistry(undefined, () => clock);
  registry.open({ key: "panel", kind: "modal" });
  registry.open({ key: "menu", kind: "menu", group: "commands", returnFocus: () => focused.push("anchor") });
  registry.open({ key: "submenu", kind: "submenu", group: "commands" });
  expect(registry.press(2, { x: 5, y: 5 }, true)).toBe(false);
  expect(registry.release(2, { x: 8, y: 8 }, false)).toBe(false);
  expect(registry.top()?.key).toBe("submenu");
  registry.press(2, { x: 5, y: 5 }, false);
  registry.release(2, { x: 13, y: 5 }, false);
  expect(registry.top()?.key).toBe("submenu");
  registry.press(3, { x: 5, y: 5 }, false);
  expect(registry.release(3, { x: 5, y: 5 }, false)).toBe(true);
  await Promise.resolve();
  expect(registry.top()?.key).toBe("panel");
  expect(registry.suppressClick(3)).toBe(true);
  clock += 1000;
  expect(registry.suppressClick(3)).toBe(false);
  expect(focused).toEqual(["anchor"]);
});

test("组合输入和按住 Escape 不关闭；确认层使父层惰性", async () => {
  const registry = createLayerRegistry();
  registry.open({ key:"background", kind:"nonmodal" });
  registry.open({ key:"confirm", kind:"confirm" });
  expect(registry.isInert("background")).toBe(true);
  registry.composition(true);
  registry.escapeKey(false, false);
  registry.composition(false);
  registry.escapeKey(true, false);
  registry.escapeKey(false, true);
  registry.escapeKey(false, false, 229);
  await Promise.resolve();
  expect(registry.top()?.key).toBe("confirm");
  registry.escapeKey(false, false);
  await Promise.resolve();
  expect(registry.isInert("background")).toBe(false);
  expect(registry.top()?.key).toBe("background");
});

test("菜单退让到左侧并避开标题栏", () => {
  expect(placeLayer("anchor-side",{width:1280,height:800},{width:180,height:240},34,{x:1092,y:146,width:180,height:36}).x).toBe(908);
  expect(placeLayer("anchor-side", {width:300,height:200}, {width:100,height:120}, 24, {x:245,y:0,width:30,height:20})).toEqual({x:141,y:32,availableWidth:284,availableHeight:160});
});

test("受保护表单 250 毫秒合并修改，过期保存不丢选区与草稿", async () => {
  const metadata: Metadata = {requestId:"r", revision:1, phase:"waiting", completed:false, readOnly:false, textBytes:0, valuesBytes:0, prompt:{kind:"form", title:{zh:"标题",en:"Title"}}};
  let rejects = true;
  const actions: string[] = [];
  const invoke: DialogCall = async (action) => {
    actions.push(action);
    if (action === "read") return {ok:true,result:metadata};
    if (action === "edit" && rejects) return {ok:false,code:"conflict"};
    return {ok:true,result:{revision:2}};
  };
  const session = await DialogSession.open(invoke), pending: (() => void)[] = [], waits: number[] = [];
  const draft = protectedDraft(session, () => {}, (next,ms) => { pending.push(next); waits.push(ms); return () => { const index=pending.indexOf(next); if(index>=0)pending.splice(index,1); }; });
  draft.change({text:"",values:{field:"ni"}});
  draft.change({text:"",values:{field:"你好"}});
  draft.select(1,2);
  expect(waits).toEqual([250,250]); expect(pending.length).toBe(1); expect(actions).toEqual(["read"]);
  let failed = false;
  try { await draft.choose(false); } catch { failed = true; }
  expect(failed).toBe(true);
  expect(draft.snapshot()).toEqual({inputs:{text:"",values:{field:"你好"}},position:{anchor:1,head:2}});
  rejects = false; await draft.choose(false); await session.ack();
  expect(actions).toEqual(["read","edit","edit","submit","ack"]);
});
