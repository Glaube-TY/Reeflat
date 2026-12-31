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
  await app.waitUntil(()=>app.layout("id:protected-surface")?.width===440);
  expect(app.layout("id:protected-surface")!.y).toBe(34);
  await app.type("label:Name","海风");
  await app.setViewport(1024,780);
  await app.waitUntil(()=>app.layout("id:protected-surface")?.width===760);
  expect(app.value("label:Name")).toBe("海风");
  await app.press("id:Back");
  await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:Back"));
  expect(writes).toEqual(["edit","false","ack"]);
 }finally{app.dispose();}
});

for(const accept of [false,true])test("系统确认只按一次选择结算受保护请求 "+accept,async()=>{
 const writes:string[]=[];
 const prompt={kind:"confirm",title:{zh:"确认",en:"Confirm"}};
 const app=await open("./DialogWitness.tsx",{platform:"windows",host:{handlers:{
  command:(packet:unknown)=>{
   const {id,operationId,input}=JSON.parse(String(packet));
   const action=operationId.split(".").at(-1);
   if(action!=="read")writes.push(action==="submit"?String(input.confirmed):action);
   return JSON.stringify({id,ok:true,result:{requestId:"form",revision:1,phase:"waiting",completed:writes.length>0,prompt,textBytes:0,valuesBytes:0}});
  }
 }}});
 try{
  app.onDialog(request=>request.buttons[accept?1:0]);
  await app.press("id:edit");
  await app.waitUntil(()=>writes.includes("ack"));
  expect(app.dialogs().length).toBe(1);
  expect(writes).toEqual([String(accept),"ack"]);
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
  expect(app.value("id:origin")).toBe("原");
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

test("组件按钮无工作台项，子菜单与刷新仅执行一次，撤权即拒绝",async()=>{
 const app=await open("./LayerWitness.tsx",{width:820,height:600,platform:"windows",host:{params:{interactions:true}}});
 try{
  expect(app.shows("text:Help")).toBe(false);
  await app.hover("id:help");
  await app.waitFor("text:Help");
  await app.hover("id:local");
  await app.waitUntil(()=>!app.shows("text:Help"));
  await app.press("id:local");
  await app.waitFor("text:Refresh");
  expect(app.shows("text:More")).toBe(false);
  await app.press("text:Refresh");
  await app.waitFor("text:Count 1");
  await app.press("text:Apply");
  await app.waitFor("text:Count 2");
  await app.waitUntil(()=>!app.shows("text:Apply"));
  await app.rightClick("id:panel");
  await app.waitFor("text:More");
  await app.press("text:More");
  await app.waitFor("text:Workbench");
  await app.press("text:Workbench");
  await app.waitFor("text:Count 3");
  await app.press("id:local");
  await app.waitFor("text:Apply");
  await app.host.send("disable");
  if(app.shows("text:Apply"))await app.press("text:Apply");
  expect(app.shows("text:Count 3")).toBe(true);
 }finally{app.dispose();}
});

test("底边富预览按正文生长，长文限制编辑器高度并留出视口边距",async()=>{
 for(const previewSource of ["短笔记","长笔记\n".repeat(60)]){
  const app=await open("./LayerWitness.tsx",{width:820,height:480,platform:"windows",host:{params:{interactions:true,previewSource}}});
  try{
   await app.hover("id:note");
   await app.waitFor("id:markdown-input");
   const content=app.layout("id:preview-content")!,editor=app.layout("id:markdown-input")!;
   expect(content.y+content.height<=480-12).toBe(true);
   expect(content.clipped||editor.clipped).toBe(false);
   expect(editor.height>=16&&content.height<=480*.7).toBe(true);
   expect(previewSource.includes("\n")?content.height>180:content.height<140).toBe(true);
  }finally{app.dispose();}
 }
});

test("富预览只在指针抵达时出现，触发器键盘与触控可达",async()=>{
 for(const platform of ["windows","android"] as const){
  const app=await open("./LayerWitness.tsx",{width:640,height:560,platform,host:{params:{interactions:true}}});
  try{
   expect(app.shows("text:Preview Note")).toBe(false);
   if(platform==="windows"){
    await app.hover("id:note");
    await app.waitFor("text:Preview Note");
    await app.hover("id:local");
    await app.waitUntil(()=>!app.shows("text:Preview Note"));
   }
   await app.press("id:note");
   await app.waitFor("text:Preview Note");
   expect(app.shows("id:dialog-backdrop")).toBe(false);
   await app.keyboard.press("escape");
   await app.waitUntil(()=>!app.shows("text:Preview Note"));
  }finally{app.dispose();}
 }
});
