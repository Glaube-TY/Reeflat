import { expect, test } from "nsh/test";
import { resolveTokens, themeSession } from "./appearance";
import { light, dark } from "./kestrel";
import rules from "./kestrel-rules.json";
import { installedTheme } from "./theme-resources";
import { icons } from "./icons";

type Token = keyof typeof light;
const row = {key:"kestrel-web",context:"space",installationId:"package",revision:2,installed:true,enabled:true,registered:true};
const entry = "tokens.css";
const css = rules.map(rule => {
  const block = rule.selector + "{" + rule.declarations.map(([key,value])=>"--rf-"+key+":"+value+";").join("") + "}";
  return rule.media ? "@media (prefers-color-scheme: "+rule.media+"){"+block+"}" : block;
}).join("");

test("自足入口经资源桥覆盖单个语义色，其他变量保持原级联", async () => {
  const installed = installedTheme({...row,appearance:{entry,resources:[entry],icons:{}}},async (_,input) => {
    expect(input.path).toBe(entry);
    const source=css + ":root{--rf-accent:#345678}";
    return {ok:true,result:{mime:"text/css",base64:btoa(source),totalBytes:source.length,sha256:"a".repeat(64)}};
  });
  for (const mode of ["system","light","dark"] as const) {
    for (const system of ["light","dark"] as const) {
      const base = (mode === "system" ? system : mode) === "dark" ? dark : light;
      const mounted = await installed.load(mode,system);
      const values = resolveTokens(mode,system,mounted.style);
      expect(values.accent).toBe("#345678");
      expect(values["focus-color"]).toBe("#345678");
      expect(values.canvas).toBe(base.canvas);
      expect(values).toEqual(resolveTokens(mode,system,{accent:"#345678"}));
      expect(resolveTokens(mode,system,{canvas:base.canvas})).toEqual(base);
    }
  }
});

test("多字节样式跨片后按解码字符而非原始字节判断长度",async()=>{
 const source="\xe3\x80\x80".repeat(90000)+":root{--rf-accent:#345678}";
 const offsets:number[]=[];
 const installed=installedTheme({...row,appearance:{entry,resources:[entry],icons:{}}},async(_,input)=>{
  const offset=Number(input.offset);
  offsets.push(offset);
  const base64=btoa(source.slice(offset,offset+Number(input.length)));
  return {ok:true,result:{mime:"text/css",base64,totalBytes:source.length,sha256:"a".repeat(64)}};
 });
 expect((await installed.load()).style?.accent).toBe("#345678");
 expect(offsets).toEqual([0,192*1024]);
});

test("乱序与坏声明不污染有效依赖，颜色和单位不能越界", () => {
  const overrides = {accent:"var(--rf-success)",success:"#12345678",surface:"var(--rf-danger)",danger:"var(--rf-surface)",
    text:"var(--rf-missing)",radius:"0.3em",space:"calc(1px / 0)",warning:"rgb(256 3 4 / 10%)",
    info:"rgb(1 2 3 / 101%)","disabled-opacity":"1.5","button-shadow":"url(elsewhere)",border:"#12345",caret:"rgb(1 2 3 / 50%)",unexpected:"#bbbbbb"};
  const values = resolveTokens("light","light",overrides);
  expect(values).toEqual(resolveTokens("light","light",Object.fromEntries(Object.entries(overrides).reverse())));
  expect(values["focus-color"]).toBe("#12345678");
  expect(values.caret).toBe("#01020380");
  for (const key of ["surface","danger","text","radius","space","warning","info","disabled-opacity","button-shadow","border"] as const) {
    expect(values[key]).toBe(light[key]);
  }
  expect(Object.hasOwn(values,"unexpected")).toBe(false);
});

test("读取图标时授权已失效，不能发布已读样式",async()=>{
 const source=":root{--rf-accent:#123456}";
 const installed=installedTheme({...row,appearance:{entry,resources:[entry,"add.svg"],icons:{"reeflat-add":"add.svg"}}},async(_,input)=>
  input.path===entry?{ok:true,result:{mime:"text/css",base64:btoa(source),totalBytes:source.length,sha256:"a".repeat(64)}}:{ok:false,code:"forbidden"});
 const colors:string[]=[];
 await themeSession(snapshot=>colors.push(snapshot.tokens.accent))(row.key,[installed],"dark","dark",false);
 expect(colors).toEqual([dark.accent]);
});

test("过深引用与指数展开受限且不影响独立颜色", () => {
  const chain = (Object.keys(light) as Token[]).filter(key => light[key].startsWith("#") && key !== "accent").slice(0,48);
  const overrides:Partial<Record<Token,string>> = {accent:"#345678"};
  chain.forEach((key,index) => overrides[key] = index ? "var(--rf-"+chain[index-1]+")" : "#010203");
  const shadows = ["button-shadow","input-shadow","card-shadow","panel-shadow","menu-shadow","dialog-shadow","toast-shadow"] as const;
  shadows.forEach((key,index) => overrides[key] = index ? ("var(--rf-"+shadows[index-1]+")").repeat(8) : "none");
  const values = resolveTokens("system","light",overrides);
  expect(values[chain[47]]).toBe(light[chain[47]]);
  expect(values[chain[1]]).toBe("#010203");
  expect(values["toast-shadow"]).toBe(light["toast-shadow"]);
  expect(values.accent).toBe("#345678");
});

test("坏图标逐个回落，取消读取后不再访问包或发布旧结果", async () => {
  const reads:string[] = [];
  let active = true;
  const installed = installedTheme({...row,appearance:{entry,resources:[entry,"a.png","b.svg"],icons:{"reeflat-add":"a.png","reeflat-close":"b.svg"}}},async (_,input) => {
    const path = String(input.path);
    reads.push(path);
    if (reads.length === 1) active = false;
    const mime = path === entry ? "text/css" : path === "a.png" ? "image/png" : "image/svg+xml";
    const source = path === entry ? ":root{--rf-accent:#456789}" : "<svg onload='invalid'></svg>";
    return {ok:true,result:{mime,base64:input.length?btoa(source):"",totalBytes:source.length,sha256:(path==="a.png"?"a":"b").repeat(64)}};
  });
  const snapshots:Parameters<Parameters<typeof themeSession>[0]>[0][] = [];
  const apply = themeSession(snapshot => snapshots.push(snapshot));
  await apply(row.key,[installed],"light","light",false,()=>active);
  expect(reads).toEqual([entry]);
  expect(snapshots.length).toBe(0);
  active = true;
  await apply(row.key,[installed],"light","light",false,()=>active);
  expect(reads).toEqual([entry,entry,"a.png"]);
  expect(snapshots[0].tokens.accent).toBe("#456789");
  void snapshots[0].icons["reeflat-add"];
  void snapshots[0].icons["reeflat-close"];
  for(let step=0;step<16;step++)await Promise.resolve();
  expect(reads).toEqual([entry,entry,"a.png","a.png","b.svg","a.png","b.svg"]);
  expect(snapshots[0].icons["reeflat-add"]).toEqual(icons["reeflat-add"]);
  expect(snapshots[0].icons["reeflat-close"]).toEqual(icons["reeflat-close"]);
});
