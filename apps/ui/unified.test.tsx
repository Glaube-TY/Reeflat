import { expect, test } from "nsh/test";
import {activeRequest,showForm,closeForm} from "./FormRequests";
import { preferredLanguage, translate } from "./language";
import { DialogSession, type DialogCall, type Metadata } from "./dialog-session";
import { protectedDraft } from "./dialog-draft";
import { light, dark } from "./kestrel";

test("双态字阶、语言与不同的强调色和主按钮色", () => {
  for (const tokens of [light, dark]) {
    expect(["type-font-size","type-size-small","type-size-label","type-size-heading","type-size-title","type-size-display"].map(name => Math.round(parseFloat(tokens[name as keyof typeof tokens])))).toEqual([14,12,13,16,20,26]);
  }
  expect([light.accent, dark.accent, light["primary-bg"], dark["primary-bg"]]).toEqual(["#005bbf","#88bfff","#0065d9","#65acff"]);
  expect(preferredLanguage("system", ["de","en-GB","zh-CN"])).toBe("en");
  expect(preferredLanguage("system", ["de"])).toBe("zh");
  expect(translate("zh", "account.cloudHub")).toBe("官方云中枢");
  expect(translate("en", "__proto__")).toBe("__proto__");
});

test("提交中打开子请求，迟到的关闭不能误结算新请求",async()=>{
 let complete:(ok:boolean)=>void=()=>{};
 const decision=new Promise<boolean>(resolve=>complete=resolve);
 const parent={key:"edit",beforeClose:()=>decision,content:()=>null};
 const child={key:"details",content:()=>null};
 showForm(parent);
 const pending=closeForm(parent);
 expect(await closeForm(parent)).toBe(false);
 showForm(child);
 complete(true);
 expect(await pending).toBe(false);
 expect(activeRequest()===child).toBe(true);
 expect(await closeForm(child)).toBe(true);
 expect(await closeForm(child)).toBe(false);
 expect(activeRequest()===parent).toBe(true);
 expect(await closeForm(parent)).toBe(true);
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
