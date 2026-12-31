import {expect,open,test} from "nsh/test";
import {dialogMode} from "./Dialog";

test("确认保持居中，短选择用底部面板，编辑和多字段提供返回入口",()=>{
 const title={zh:"编辑",en:"Edit"},field={key:"name",kind:"text",label:title};
 for(const touch of [true,false]){
  for(const width of [360,1280]){
   for(const kind of ["confirm","alert"] as const)expect(dialogMode({kind,title},touch,width)).toBe("center");
   for(const kind of ["markdown","editor"] as const)expect(dialogMode({kind,title},touch,width)).toBe("page");
   expect(dialogMode({kind:"form",title,fields:[field,{...field,key:"tag"}]},touch,width)).toBe("page");
   expect(dialogMode({kind:"form",title,fields:[{...field,kind:"choice"}]},touch,width)).toBe("sheet");
   expect(dialogMode({kind:"form",title,fields:[{...field,kind:"markdown"}]},touch,width)).toBe("page");
   expect(dialogMode({kind:"form",title,fields:[field]},touch,width)).toBe(touch||width===360?"sheet":"center");
  }
 }
});

test("同一受保护编辑页跨窄宽保留草稿，返回一次且拒绝重复提交",async()=>{
 const writes:string[]=[];
 const name=(en:string)=>({en,zh:en});
 const prompt={kind:"form",title:name("Details"),fields:["Name","Tag"].map(key=>({key,kind:"text",label:name(key)}))};
 const app=await open("./DialogWitness.tsx",{platform:"windows",width:440,height:580,host:{handlers:{
  command:(packet:unknown)=>{
   const {id,operationId,input}=JSON.parse(String(packet));
   expect(input.requestId).toBe("form");
   const action=operationId.split(".").at(-1);
   if(action!=="read")writes.push(action==="submit"?String(input.confirmed):action);
   return JSON.stringify({id,ok:true,result:{requestId:"form",revision:2,phase:"waiting",completed:writes.includes("false"),prompt,textBytes:0,valuesBytes:0}});
  }
 }}});
 try{
  await app.press("id:edit");
  await app.waitFor("id:Back");
  await app.waitUntil(()=>app.layout("id:protected-dialog-form")?.width===440);
  expect(app.layout("id:protected-dialog-form")!.y).toBe(34);
  await app.type("label:Name","海风");
  await app.setViewport(1024,780);
  await app.waitUntil(()=>app.layout("id:protected-dialog-form")?.width===760);
  expect(app.value("label:Name")).toBe("海风");
  await app.press("id:Back");
  await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:Back"));
  expect(writes).toEqual(["edit","false","ack"]);
 }finally{app.dispose();}
});

test("局部主题热切保留草稿，主按钮文字跟随实际底色",async()=>{
 const app=await open("./LayerWitness.tsx",{platform:"windows",colorScheme:"light",host:{params:{
  stylesheet:":root{--rf-primary-bg:#176b62}:root[data-rf-mode=dark]{--rf-primary-bg:#30766e}",
 }}});
 try{
  await app.waitUntil(()=>app.viewStyle("id:新建")?.backgroundColor==="#176b62ff");
  await app.type("id:origin","草稿");
  await app.setColorScheme("dark");
  await app.waitUntil(()=>app.viewStyle("id:新建")?.backgroundColor==="#30766eff");
  expect(app.spanStyle("text:新建").color).toBe("#ffffffff");
  await app.hover("id:新建");
  expect(app.viewStyle("id:新建")?.backgroundColor).toBe("#2c6d65ff");
  expect(app.spanStyle("text:新建").color).toBe("#ffffffff");
  await app.hover("id:移除");
  expect(app.viewStyle("id:移除")?.backgroundColor).toBe("#313137ff");
  expect(app.value("id:origin")).toBe("草稿");
 }finally{app.dispose();}
});

test("手选浅色不会覆盖系统暗色，恢复跟随读取最新偏好",async()=>{
 const app=await open("./LayerWitness.tsx",{platform:"windows",colorScheme:"light",host:{handlers:{
  "appearance.preference":(packet:unknown)=>JSON.parse(String(packet)).value,
 }}});
 try{
  await app.host.send("mode","light");
  await app.waitFor("text:zh:light");
  await app.setColorScheme("dark");
  expect(app.viewStyle("id:appearance-canvas")?.backgroundColor).toBe("#f5f5f7ff");
  await app.host.send("mode","system");
  await app.waitFor("text:zh:system");
  expect(app.viewStyle("id:appearance-canvas")?.backgroundColor).toBe("#141416ff");
 }finally{app.dispose();}
});

test("原生主题热切保留模态焦点、UTF-16 输入和滚动；写入失败保持现值",async()=>{
 let allows=true;
 const calls:{key:string;value:string}[]=[];
 const app=await open("./LayerWitness.tsx",{width:420,height:340,platform:"windows",colorScheme:"light",host:{handlers:{
  "appearance.preference":(packet:unknown)=>{
   const request=JSON.parse(String(packet)) as {key:string;value:string};
   calls.push(request);
   if(!allows)throw Error("unavailable");
   return request.value;
  },
 }}});
 try{
  await app.type("id:origin","原");
  await app.press("id:open");
  await app.waitFor("text:focus:first");
  expect(JSON.stringify(app.accessibility()).includes("原焦点")).toBe(false);
  for(const direction of ["tab","shift+tab"]){
   for(let round=0;round<2;round++){
    await app.keyboard.press(direction);
    await app.waitFor("text:focus:second");
    await app.keyboard.press(direction);
    await app.waitFor("text:focus:first");
   }
  }
  await app.keyboard.press("shift+tab");
  await app.waitFor("text:focus:second");
  await app.type("id:second","🌊中文");
  await app.scroll("id:layer-scroll",140);
  const marker=app.texts().find(value=>value.startsWith("scroll:"))!;
  expect(Number(marker.slice(7))).toBeGreaterThan(0);
  await app.host.send("mode","dark");
  expect(app.texts()).toContain("zh:dark");
  expect(app.viewStyle("id:appearance-canvas")?.backgroundColor).toBe("#141416ff");
  expect(app.texts()).toContain(marker);
  expect(app.texts()).toContain("focus:second");
  expect(app.value("id:second")).toBe("🌊中文");
  await app.host.send("language","en");
  expect(app.texts()).toContain("en:dark");
  allows=false;
  await app.host.send("mode","light");
  expect(app.texts()).toContain("en:dark");
  expect(calls).toEqual([{key:"reeflat.appearanceMode",value:"dark"},{key:"language",value:"en"},{key:"reeflat.appearanceMode",value:"light"}]);
  await app.compose("id:second","ni");
  await app.host.send("sibling",true);
  expect(app.value("id:second")).toBe("🌊中文");
  await app.keyboard.press("escape");
  expect(app.shows("id:foreground")).toBe(true);
  await app.compose("id:second","");
  await app.keyboard.press("escape");
  await app.waitFor("text:focus:origin");
  expect(app.shows("id:foreground")).toBe(false);
 }finally{app.dispose();}
});
