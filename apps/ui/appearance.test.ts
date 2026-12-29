import { expect, test } from "nsh/test";
import { resolveTokens, themeSession, type ThemePackage } from "./appearance";
import { dark, light } from "./kestrel";
import { icons } from "./icons";
import { installedTheme } from "./theme-resources";
type Snapshot = Parameters<Parameters<typeof themeSession>[0]>[0];

test("原 CSS 级联依赖在系统、显式模式与包覆盖后解析", () => {
  for (const [mode,system,expected] of [["light","dark",light],["dark","light",dark],["system","dark",dark],["system","light",light]] as const) {
    const tokens = resolveTokens(mode,system);
    expect(Object.keys(tokens).length).toBe(416);
    for (const key of Object.keys(light) as (keyof typeof light)[]) expect(tokens[key]).toBe(expected[key]);
  }
  const custom = resolveTokens("light","light",{accent:"#123456", "surface-soft":"var(--rf-missing)"});
  expect(custom["focus-color"]).toBe("#123456"); expect(custom["surface-soft"]).toBe(light["surface-soft"]);
});

test("样式、图标、组合、加载失败与安全模式保持选中键", async () => {
  const snapshots: {selected:string;resolved:string;revision?:string;tokens:Record<keyof typeof light,string>;icons:typeof icons}[] = [];
  const switchTo = themeSession(snapshot => snapshots.push(snapshot));
  const row = (load: ThemePackage["load"]):ThemePackage => ({key:"package",installationId:"installation"+snapshots.length,revision:"7",registered:true,available:true,enabled:true,installed:true,load});
  for (const [style,icon] of [[true,false],[false,true],[true,true]]) {
    await switchTo("package",[row(async()=>({style:style?{accent:"#123456"}:undefined,icons:icon?{"reeflat-add":icons["reeflat-close"]}:undefined}))],"light","light",false);
    const current=snapshots.at(-1)!;
    expect(current.tokens.accent).toBe(style?"#123456":light.accent);
    expect(current.icons["reeflat-add"]).toEqual(icon?icons["reeflat-close"]:icons["reeflat-add"]);
    expect(current.revision).toBe("7");
  }
  await switchTo("package",[row(async()=>{throw Error("bad_package");})],"dark","dark",false);
  expect(snapshots.at(-1)!.selected).toBe("package"); expect(snapshots.at(-1)!.resolved).toBe("kestrel-web");
  let read=false;
  await switchTo("package",[row(async()=>{read=true;return {};})],"system","dark",true);
  expect(read).toBe(false); expect(snapshots.at(-1)!.tokens.accent).toBe(dark.accent);
});

test("空闲与开关设置不重复加载同一主题",async()=>{
 const snapshots:Snapshot[]=[];
 const apply=themeSession(value=>snapshots.push(value));
 const row:ThemePackage={key:"test",installationId:"one",revision:"1",registered:true,installed:true,enabled:true,load:async()=>({})};
 for(let iteration=0;iteration<15;iteration++)await apply("test",[{...row}],"system","light",false);
 expect(snapshots.length).toBe(1);
 await apply("test",[{...row,revision:"2"}],"system","light",false);
 expect(snapshots.length).toBe(2);
});

test("本机资源桥锁住同一修订并逐个回退图标与样式",async()=>{
 const snapshots:Snapshot[]=[];
 const apply=themeSession(value=>snapshots.push(value));
 const requests:{operation:string;revision:unknown;path:unknown}[]=[];
 const css=":root{--rf-accent:#123456;--rf-surface-soft:var(--rf-missing)} :root[data-rf-mode=dark]{--rf-accent:#224466}";
 const theme=installedTheme({key:"theme",context:"context",installationId:"fixture",revision:7,installed:true,enabled:true,registered:true,
   appearance:{entry:"colors.css",resources:["colors.css","custom.png","broken.png"],icons:{"reeflat-close":"custom.png","reeflat-add":"broken.png"}}},
   async(operation,input)=>{
    requests.push({operation,revision:input.installationRevision,path:input.path});
    if(input.path==="colors.css")return {ok:true,result:{mime:"text/css",base64:btoa(css),totalBytes:css.length,sha256:"a".repeat(64)}};
    if(input.path==="custom.png")return {ok:true,result:{mime:"image/png",base64:input.length?"iVBORw0KGgo=":"",totalBytes:8,sha256:"b".repeat(64)}};
    return {ok:false,code:"not_found"};
   });
 await apply("theme",[theme],"dark","light",false);
 const mounted=snapshots.at(-1)!;
 expect(mounted.tokens.accent).toBe("#224466");expect(mounted.tokens["surface-soft"]).toBe(dark["surface-soft"]);
 expect(requests.map(request=>request.path)).toEqual(["colors.css","custom.png"]);
 expect(mounted.icons["reeflat-close"]).toEqual(icons["reeflat-close"]);
 expect(mounted.icons["reeflat-add"]).toEqual(icons["reeflat-add"]);
 for(let step=0;step<16;step++)await Promise.resolve();
 expect(mounted.icons["reeflat-close"]).not.toEqual(icons["reeflat-close"]);
 expect(requests).toEqual(["colors.css","custom.png","custom.png","broken.png","custom.png"].map(path=>({path,revision:7,operation:"platform.plugins.resources.read"})));
 await apply("theme",[theme],"dark","light",true);
 expect(requests.length).toBe(5);expect(snapshots.at(-1)?.selected).toBe("theme");
 expect(mounted.icons["reeflat-close"]).toEqual(icons["reeflat-close"]);
 expect(snapshots.at(-1)?.icons["reeflat-close"]).toEqual(icons["reeflat-close"]);
});
