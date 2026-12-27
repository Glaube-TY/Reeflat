import {expect,open,test} from "nsh/test";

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
  expect(app.viewStyle("id:appearance-canvas")?.backgroundColor).toBe("#111317ff");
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
  await app.keyboard.press("escape");
  expect(app.shows("id:foreground")).toBe(true);
  await app.compose("id:second","");
  await app.keyboard.press("escape");
  await app.waitFor("text:focus:origin");
  expect(app.shows("id:foreground")).toBe(false);
 }finally{app.dispose();}
});
