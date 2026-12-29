import {expect,open,test} from "nsh/test";
import {initialLayout} from "./workbench";

function hold(){
 let release!:()=>void;
 const pending=new Promise<void>(resolve=>release=resolve);
 return {pending,release};
}

async function studio(tasks=false,count=4){
 const cells=count>4?Array.from({length:count},(_,index)=>"tile-"+index):["west","east","south","last"];
 const panels=[{workspaceId:"a",panelId:"home",moduleKey:tasks?"tasks":"calendar",viewKey:"main"},
  ...count>4?[{workspaceId:"a",panelId:"other",moduleKey:"calendar",viewKey:"main"}]:[],
  ...[...cells].reverse().map(panelId=>({workspaceId:"b",panelId,moduleKey:"calendar",viewKey:"main"})),
  {workspaceId:"c",panelId:"third",moduleKey:"calendar",viewKey:"main"}];
 const opened:string[]=[],closed:string[]=[],selected:string[]=[],reads:string[]=[],writes:string[]=[];
 const minimum:{width:number;height:number}[]=[];
 const receipts:string[]=[],delivered:string[]=[];
 const pause=new Map<string,Promise<void>>(),deny=new Set<string>();
 const surfaces=new Map<string,object>();
 let active="a",revision=0,allocated=0;
 const app=await open("./App.tsx",{width:1300,height:850,platform:"windows",clock:{},host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:true,language:"zh",mode:"light"}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.minimum":(packet:unknown)=>{minimum.push(JSON.parse(String(packet)));return "{}";},
  "window.retire":()=>true,
  "notification.ready":()=>true,
  "notification.ack":(packet:unknown)=>{receipts.push(JSON.parse(String(packet)).status);return true;},
  command:async(packet:unknown)=>{
   const {operationId:op,input,id}=JSON.parse(String(packet));
   const reject=()=>JSON.stringify({id,ok:false,code:"permission_denied"});
   let result:unknown={items:[],totalCount:0,nextCursor:null,unreadCount:0};
   if(op==="platform.workspaces.read")result={context:"room",state:"state",activeWorkspaceId:active,selectionState:String(revision),
    workspaces:[{id:"a",name:"书桌"},{id:"b",name:"阅读"},{id:"c",name:"计划"}],preferences:{revision:1,workspaceSidebarVisible:true,panelHeadersVisible:true},panels};
   if(op==="platform.workspaces.select"){
    const target=input.workspaceId;
    selected.push(target);
    await pause.get("select:"+target);
    if(deny.has("select:"+target)||input.selectionState!==String(revision))return reject();
    active=target;
    result={activeWorkspaceId:active,selectionState:String(++revision),workbenchState:"state"};
    const lostReply=pause.get("lost-reply:"+target);
    if(lostReply){
     await lostReply;
     return JSON.stringify({id,ok:false,code:"unknown"});
    }
   }
   if(op==="identity.allocate")result="01000000-0000-7000-8000-"+String(++allocated).padStart(12,"0");
   if(op==="platform.workspaces.change"||op.endsWith("layout.batch")||op.endsWith("layout.write"))writes.push(op);
   if(op==="platform.workspaces.pending")result=[];
   if(op==="platform.ui.sidebars.read")result={widths:{}};
   if(op==="platform.plugins.list")result={items:["calendar","tasks"].map(key=>({key,installed:true,enabled:true,registered:true,trustedBuiltin:true,
    views:[{key:"main",title:{zh:key,en:key},hosts:["desktopCanvas"]}]}))};
   if(op==="platform.workspaces.layout.read"){
    const index=cells.indexOf(input.panelId);
    result={layoutState:"one",layout:index<0||count>4?{...initialLayout(0,1,1),x:0,y:0}:
     {...initialLayout(0,.5,.48),x:index%2*.5,y:Math.floor(index/2)*.5+(index===0?.008:0)}};
   }
   if(op==="platform.views.open"){
    const key=input.panelId;
    opened.push(key);
    await pause.get("open:"+key);
    if(deny.has("open:"+key)||deny.has("access:"+key))return reject();
    const surface={...panels.find(panel=>panel.panelId===key),surfaceId:key,sessionId:"session-"+key,generation:1,
     trustedBuiltin:true,mount:"desktop",readOnly:false,contentRevision:1,accessGeneration:1,viewScope:"scope-"+key,
     readOperations:["events","sources","preferences","query","organization-list"]};
    surfaces.set(key,surface);
    result=surface;
   }
   if(op==="platform.views.close"){closed.push(input.surfaceId);surfaces.delete(input.surfaceId);}
   if(op==="platform.views.describe"){
    if(deny.has("access:"+input.surfaceId))return reject();
    result=surfaces.get(input.surfaceId);
   }
   if(op.startsWith("platform.events.")){
    const controls=(input.surfaceIds??[]).filter((key:string)=>!deny.has("access:"+key)).map((surfaceId:string)=>({surfaceId,navigating:false,dialog:false}));
    result={subscriptionId:"feed",sequence:0,kind:op.endsWith("subscribe")?"snapshot":"idle",value:[],accessGeneration:1,controls};
   }
   if(input.operationId==="tasks/preferences")result={state:"s",value:{}};
   if(input.operationId==="tasks/create"){writes.push(input.input.values.title);return reject();}
   if(input.operationId==="calendar/open-event")delivered.push(input.surfaceId);
   if(input.operationId==="calendar/events"||input.operationId==="tasks/query"){
    reads.push(input.surfaceId);
    await pause.get("read:"+input.surfaceId);
   }
   return JSON.stringify({id,ok:true,result});
  }
 }}});
 const frame=(key:string)=>app.shows("id:panel-frame-"+key);
 const skeleton=(key:string)=>app.shows("id:panel-skeleton-"+key);
 const ready=(key:string)=>frame(key)&&!skeleton(key)&&reads.includes(key);
 const clock=app.clock!;
 try{
  await app.waitUntil(()=>ready("home"));
  clock.pause();
  return {app,clock,cells,minimum,opened,closed,selected,reads,writes,pause,deny,frame,skeleton,ready,receipts,delivered,active:()=>active};
 }catch(error){app.dispose();throw error;}
}

test("冷切先画全部外框，按行带逐帧挂载，慢读与失败不阻塞其余卡片",async()=>{
 const {app,clock,cells,opened,reads,pause,deny,frame,skeleton,ready}=await studio();
 const confirm=hold(),slow=hold();
 pause.set("select:b",confirm.pending);pause.set("read:west",slow.pending);
 deny.add("open:east");
 try{
  await app.press("label:阅读");
  expect(cells.every(key=>frame(key)&&skeleton(key))).toBe(true);
  expect(frame("home")).toBe(false);
  await clock.runFor(100);
  expect(opened).toEqual(["home"]);
  const bounds=()=>cells.map(key=>{
   const {x,y,width,height}=app.layout("id:panel-frame-"+key)!;
   return [x,y,width,height];
  });
  const before=bounds();
  confirm.release();
  for(let step=0;step<30;step++){
   const previous=opened.length;
   await clock.runFor(10);
   expect(opened.length-previous<=1).toBe(true);
  }
  expect(opened).toEqual(["home",...cells]);
  expect(reads).toContain("west");
  expect(ready("last")&&ready("south")).toBe(true);
  expect(app.shows("id:panel-retry-east")).toBe(true);
  expect(bounds()).toEqual(before);
  deny.delete("open:east");
  await app.press("id:panel-retry-east");
  await clock.runFor(1700);
  expect(ready("east")&&skeleton("west")).toBe(true);
  expect(opened).toEqual(["home",...cells,"east"]);
  slow.release();await clock.runFor(100);
  expect(cells.every(ready)).toBe(true);
  expect(bounds()).toEqual(before);
 }finally{confirm.release();slow.release();app.dispose();}
});

test("首读超时后重试可先完成，原请求迟到不影响新面板",async()=>{
 const {app,clock,opened,closed,reads,pause,skeleton,ready}=await studio();
 const stale=hold(),retry="id:panel-retry-west";
 pause.set("read:west",stale.pending);
 try{
  await app.press("label:阅读");
  await clock.runFor(300);
  expect(skeleton("west")&&ready("last")).toBe(true);
  expect(reads.filter(key=>key==="west")).toHaveLength(1);
  await clock.runFor(4500);
  expect(app.shows(retry)).toBe(true);
  pause.delete("read:west");
  await app.press(retry);
  await clock.runFor(350);
  expect(opened.filter(key=>key==="west")).toHaveLength(2);
  expect(reads.filter(key=>key==="west")).toHaveLength(2);
  expect(ready("west")&&!app.shows(retry)).toBe(true);
  stale.release();await clock.runFor(150);
  expect(ready("west")&&!app.shows(retry)).toBe(true);
  expect(closed).toEqual(["west"]);
 }finally{stale.release();app.dispose();}
});

test("点击占位优先加载目标，热返回保持原实例且不重复读取",async()=>{
 const {app,clock,cells,opened,closed,reads,ready,skeleton}=await studio();
 try{
  await app.press("label:阅读");
  await app.press("id:panel-skeleton-last");
  await clock.runFor(300);
  expect(cells.every(ready)).toBe(true);
  expect(opened.indexOf("last")<opened.indexOf("south")).toBe(true);
  const before=[...reads];
  await app.press("label:书桌");
  expect(ready("home")).toBe(true);
  await clock.runFor(100);
  await app.press("label:阅读");
  expect(cells.every(ready)).toBe(true);
  for(let step=0;step<8;step++){
   await clock.runFor(16);
   expect(cells.some(skeleton)).toBe(false);
  }
  expect(reads).toEqual(before);
  expect(opened).toHaveLength(5);
  expect(closed).toEqual([]);
 }finally{app.dispose();}
});

test("双面板和十五面板往返，十七实例共存，前台钳制独立，热返零骨架",async()=>{
 const {app,clock,cells,minimum,opened,closed,ready,skeleton,writes}=await studio(false,15);
 try{
  await clock.runFor(200);
  const initial=minimum.at(-1)!;
  await app.press("label:阅读");
  await clock.runFor(1200);
  expect(cells.every(ready)).toBe(true);
  expect(minimum.at(-1)!.width>initial.width).toBe(true);
  expect([opened.length,closed.length]).toEqual([17,0]);
  await app.press("label:书桌");
  await clock.runFor(200);
  expect(minimum.at(-1)).toEqual(initial);
  expect(ready("home")&&ready("other")).toBe(true);
  await app.press("label:阅读");
  expect(cells.some(skeleton)).toBe(false);
  await clock.runFor(200);
  expect([opened.length,closed.length,writes.length]).toEqual([17,0,0]);
 }finally{app.dispose();}
});

test("大面板组先回收干净后台，预算耗尽时仅本卡等待，可明确重试",async()=>{
 const {app,clock,cells,opened,closed,writes,ready}=await studio(false,33);
 try{
  await clock.runFor(150);
  await app.press("label:阅读");
  await clock.runFor(1800);
  const queued=cells.filter(key=>app.shows("id:panel-retry-"+key));
  expect(queued.length).toBe(1);
  expect(closed.sort()).toEqual(["home","other"]);
  expect(opened.length-closed.length).toBe(32);
  await app.press("id:panel-retry-"+queued[0]);
  await clock.runFor(300);
  expect(ready(queued[0])).toBe(true);
  expect(opened.length-closed.length).toBe(32);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});

test("满画布的通知补建显示处理入口，不写成员和布局",async()=>{
 const {app,clock,receipts,opened,writes}=await studio();
 try{
  const route={jobId:"task",moduleKey:"tasks",viewKey:"main",detail:{operationKey:"open-task",entityId:"task"}};
  await app.host.send("notification.activate",JSON.stringify({deliveryId:"215",route,expiresAt:Date.now()+15000}));
  await clock.runFor(300);
  expect(app.shows("id:canvas-management")).toBe(true);
  expect(app.shows("id:新建工作区")&&app.shows("id:编辑工作台")).toBe(true);
  expect([receipts,opened,writes]).toEqual([["rejected"],["home"],[]]);
 }finally{app.dispose();}
});

test("通知只等待目标卡片，同视图的其他卡片挂起时仍能送达",async()=>{
 const {app,clock,pause,receipts,delivered,skeleton,ready}=await studio(true);
 const blocked=hold();
 pause.set("read:west",blocked.pending);
 try{
  await app.press("label:阅读");await clock.runFor(250);
  expect(skeleton("west")&&ready("last")).toBe(true);
  const route={jobId:"event",moduleKey:"calendar",viewKey:"main",detail:{operationKey:"open-event",entityId:"appointment"}};
  await app.host.send("notification.activate",JSON.stringify({deliveryId:"1",route,expiresAt:Date.now()+15000}));
  await clock.runFor(200);
  expect(receipts).toEqual(["opened"]);
  expect(delivered).toEqual(["last"]);
  expect(skeleton("west")).toBe(true);
 }finally{blocked.release();app.dispose();}
});

test("快速返回时过时选择仍核对末次意图，迟到租约只释放一次",async()=>{
 const {app,clock,opened,closed,selected,reads,pause,frame,ready,active}=await studio();
 const opening=hold(),confirm=hold();
 pause.set("open:west",opening.pending);pause.set("select:c",confirm.pending);
 try{
  await app.press("label:阅读");
  for(let step=0;step<20&&!opened.includes("west");step++)await clock.runFor(10);
  expect(opened).toEqual(["home","west"]);
  await app.press("label:计划");
  await clock.runFor(50);
  expect(frame("third")).toBe(true);
  await app.press("label:书桌");
  expect(ready("home")).toBe(true);
  confirm.release();await clock.runFor(80);
  opening.release();await clock.runFor(200);
  expect(selected).toEqual(["b","c","a"]);
  expect(active()).toBe("a");
  expect(ready("home")).toBe(true);
  expect(closed.filter(key=>key==="west")).toEqual(["west"]);
  expect(reads.includes("west")||opened.includes("third")).toBe(false);
 }finally{opening.release();confirm.release();app.dispose();}
});

test("选择已提交但回包丢失，快速返回仍将宿主与界面定在原工作区",async()=>{
 const {app,clock,opened,selected,pause,frame,ready,active}=await studio();
 const lost=hold();
 pause.set("lost-reply:b",lost.pending);
 try{
  await app.press("label:阅读");
  await clock.runFor(60);
  expect(active()).toBe("b");
  expect(frame("west")).toBe(true);
  await app.press("label:书桌");
  expect(ready("home")).toBe(true);
  lost.release();await clock.runFor(250);
  expect(active()).toBe("a");
  expect(selected).toEqual(["b","a"]);
  expect(ready("home")&&!frame("west")).toBe(true);
  expect(opened).toEqual(["home"]);
 }finally{lost.release();app.dispose();}
});

test("确认失败退回原工作区，撤权后禁止复用热内容",async()=>{
 const {app,clock,opened,deny,frame,ready,active}=await studio(true);
 const field="label:新建任务";
 try{
  expect(app.shows(field)).toBe(true);
  deny.add("select:b");
  await app.press("label:阅读");
  await clock.runFor(120);
  expect(active()).toBe("a");
  expect(ready("home")&&!frame("east")).toBe(true);
  expect(opened).toEqual(["home"]);
  deny.delete("select:b");
  await app.press("label:阅读");await clock.runFor(240);
  expect(ready("last")).toBe(true);
  deny.add("access:home");
  await clock.runFor(850);
  await app.press("label:书桌");
  expect(app.shows(field)).toBe(false);
  await clock.runFor(150);
  expect(active()).toBe("a");
  expect(app.shows(field)).toBe(false);
 }finally{app.dispose();}
});

test("离开时草稿保存被拒绝，保留原输入且不预览目标",async()=>{
 const {app,clock,selected,opened,writes,frame}=await studio(true);
 const field="label:新建任务";
 try{
  await app.type(field,"海岸测量");
  await app.press("label:阅读");
  await clock.runFor(160);
  expect(writes).toEqual(["海岸测量"]);
  expect(frame("home")&&!frame("west")).toBe(true);
  expect(app.value(field)).toBe("海岸测量");
  expect(selected).toEqual([]);
  expect(opened).toEqual(["home"]);
 }finally{app.dispose();}
});
