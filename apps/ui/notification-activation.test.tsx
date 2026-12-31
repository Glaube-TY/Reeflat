import {expect,open,test} from "nsh/test";
import {initialLayout,type Member} from "./workbench";
import type {NoticeRoute} from "./notification-feed";

async function workbench(panels:Member[]=[],mobile=false){
 const receipts:string[]=[],selections:string[]=[],opened:string[]=[],events:string[]=[];
 const surfaces=new Map<string,unknown>();
 const around:string[]=[];
 let noticeRevision=0,enabled=true;
 const notice=(jobId:string)=>({jobId,provider:"calendar",status:"accepted",deliveryState:"accepted",fireAt:jobId!=="待处理提醒"?new Date(2020,11,28,15,10).getTime():Date.now(),state:"s",
  payload:{title:{zh:jobId,en:jobId},body:{zh:noticeRevision?"靠泊更新"+noticeRevision:"",en:""}}});
 let ready=false,activeWorkspaceId="one",changes=0,dismissed=0,allocated=0;
 const app=await open("./App.tsx",{width:mobile?390:1100,height:760,platform:mobile?"android":"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:!mobile,mobile,android:mobile,safe:true,language:"zh",mode:"light"}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.retire":()=>true,
  "notification.ready":()=>{ready=true;return true;},
  "notification.ack":(packet:unknown)=>{
   const {deliveryId,status}=JSON.parse(String(packet));
   receipts.push(deliveryId+"-"+status);return true;
  },
  command:(packet:unknown)=>{
   const {operationId:operation,input,id}=JSON.parse(String(packet));
   let result:unknown={items:[],totalCount:0,nextCursor:null,unreadCount:0};
   if(operation==="platform.workspaces.read"){
    const remote=input.moduleKey&&panels.find(row=>row.moduleKey===input.moduleKey&&row.viewKey===input.viewKey);
    const panelWorkspace=input.workspaceId??remote?.workspaceId??activeWorkspaceId;
    result={context:"context",state:"state",activeWorkspaceId,selectionState:"s"+selections.length,panelWorkspace,
     workspaces:[{id:panelWorkspace,name:panelWorkspace==="one"?"甲":"乙"}],preferences:{revision:1,workspaceSidebarVisible:true,panelHeadersVisible:true},
     panels:panels.filter(row=>row.workspaceId===panelWorkspace)};
   }
   if(operation==="platform.workspaces.select"){
    activeWorkspaceId=input.workspaceId;selections.push(activeWorkspaceId);
    result={activeWorkspaceId,selectionState:"s"+selections.length,workbenchState:"state"};
   }
   if(operation==="identity.allocate")result="01000000-0000-7000-8000-"+String(++allocated).padStart(12,"0");
   if(operation==="platform.workspaces.pending")result=[];
   if(operation==="platform.settings.shared.read")result={state:"saved",value:{schema:1,icons:[],cards:[],tabs:[]}};
   if(operation==="platform.workspaces.change"){
    changes++;
    if(input.action==="createPanel"){
     const {panelId,workspaceId,moduleKey,viewKey}=input;
     panels.push({panelId,workspaceId,moduleKey,viewKey});
    }
   }
   if(operation==="platform.plugins.list")result={items:[{key:"calendar",installed:true,enabled:true,registered:true,trustedBuiltin:true,
    views:[{key:"main",title:{zh:"日历",en:"Calendar"},hosts:["desktopCanvas"]}]}]};
   if(operation==="platform.ui.sidebars.read")result={widths:{}};
   if(operation==="platform.workspaces.layout.read")result={layoutState:"one",layout:initialLayout(0)};
   if(operation==="platform.views.open"){
    opened.push(input.panelId);
    result={...panels.find(panel=>panel.panelId===input.panelId),surfaceId:input.panelId,sessionId:"session"+input.panelId,generation:1,
     trustedBuiltin:true,readOnly:false,mount:"desktop",contentRevision:1};
    surfaces.set(input.panelId,result);
   }
   if(operation==="platform.views.describe")result=surfaces.get(input.surfaceId);
   if(input.operationId==="calendar/open-event"){
    events.push(input.surfaceId+"-"+input.input.id);
    if(input.input.id==="gone")return JSON.stringify({ok:false,id,code:"not_found"});
   }
   if(operation.startsWith("platform.events."))result={subscriptionId:"stream",sequence:0,kind:operation.endsWith("subscribe")?"snapshot":"idle",value:[],notificationRevision:noticeRevision?String(noticeRevision):undefined};
   if(operation==="platform.notifications.dismiss"&&++dismissed===1)return JSON.stringify({ok:false,id,code:"unavailable"});
   if(operation==="platform.notifications.list"){
    if(!enabled)return JSON.stringify({ok:true,id,result:{items:[],nextCursor:null,coverageUntil:Date.now(),unreadCount:0,errors:[]}});
    const history=input.feed==="history";
    if(input.around){
     around.push(input.around);
     return JSON.stringify({ok:true,id,result:{items:[notice(input.around)],feed:input.around==="待处理提醒"?"pending":"history",nextCursor:null,coverageUntil:Date.now(),unreadCount:1,errors:[]}});
    }
    result={items:input.feed==="upcoming"?[]:[notice(history?input.cursor?"更早提醒":"历史提醒":"待处理提醒")],
     nextCursor:history&&!input.cursor?"next":null,coverageUntil:Date.now(),unreadCount:1,errors:[]};
   }
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 const send=(deliveryId:string,route:NoticeRoute,expiresAt=Date.now()+15000)=>app.host.send("notification.activate",JSON.stringify({deliveryId,route,expiresAt}));
 return {app,send,around,enable:(value:boolean)=>{enabled=value;noticeRevision++;},ready:()=>ready,receipts,selections,opened,events,changes:()=>changes,dismissed:()=>dismissed};
}

test("桌面铃铛侧浮层和移动底部面板的通知操作可达，失败保留原项并可重试",async()=>{
 for(const mobile of [false,true]){
  const {app,dismissed}=await workbench([],mobile);
  try{
   await app.waitFor("label:通知中心");
   const bell=app.layout("label:通知中心")!;
   await app.press("label:通知中心");
   await app.waitFor("label:标为已读");
   await app.waitUntil(()=>{
    const surface=app.layout("id:notification-surface");
    return !!surface&&(mobile?Math.abs(surface.y+surface.height-760)<1:surface.x>=bell.x+bell.width);
   });
   const check=(selector:string)=>{
    const box=app.layout(selector)!,minimum=mobile?48:44;
    expect(box.width>=minimum&&box.height>=minimum&&!box.clipped&&!box.hidden).toBe(true);
   };
   for(const selector of ["id:notification-close","label:待处理提醒","label:标为已读","label:历史"])check(selector);
   expect(app.shows("text:今天")).toBe(true);
   await app.press("label:标为已读");
   await app.waitFor("label:重试");
   check("label:重试");
   expect(app.shows("text:待处理提醒")).toBe(true);
   await app.press("label:重试");
   await app.waitUntil(()=>!app.shows("label:重试"));
   await app.press("label:标为已读");
   await app.waitUntil(()=>!app.shows("text:待处理提醒"));
   expect(dismissed()).toBe(2);
   await app.press("label:历史");
   await app.waitFor("label:更多通知");
   check("label:更多通知");
   expect(app.shows("text:2020年12月28日")).toBe(true);
   expect(app.shows("id:notification-stream")).toBe(true);
   await app.press("label:更多通知");
   await app.waitFor("text:更早提醒");
   expect(app.shows("text:历史提醒")).toBe(true);
   expect(app.count("text:2020年12月28日")).toBe(1);
   await app.press("id:notification-close");
   await app.waitUntil(()=>!app.shows("id:notification-surface"));
  }finally{app.dispose();}
 }
});

test("通知流随来源停用和恢复就地更新",async()=>{
 const {app,enable}=await workbench();
 try{
  await app.waitFor("label:通知中心");
  await app.press("label:通知中心");
  await app.waitFor("text:待处理提醒");
  enable(false);
  await app.waitUntil(()=>!app.shows("text:待处理提醒"));
  expect(app.shows("id:notification-surface")).toBe(true);
  enable(true);
  await app.waitFor("text:待处理提醒");
 }finally{app.dispose();}
});

for(const mobile of [false,true])test((mobile?"手机":"桌面")+"通知激活按投递号去重，过期或缺少目标拒绝，按 around 直达且不标已读",async()=>{
 const {app,send,around,ready,receipts,dismissed}=await workbench([],mobile);
 try{
  await app.waitUntil(ready);
  await send("1",{center:true,jobId:"待处理提醒"});
  await send("1",{center:true,jobId:"历史提醒"});
  await app.waitUntil(()=>receipts.length===1);
  expect(app.shows("id:notification-highlight")).toBe(true);
  expect(app.shows("text:待处理提醒")).toBe(true);
  await send("2",{center:true,jobId:"更早提醒"});
  await app.waitUntil(()=>receipts.length===2);
  expect(app.shows("id:notification-highlight")).toBe(true);
  expect(app.shows("text:更早提醒")).toBe(true);
  await send("3",{center:true,jobId:"待处理提醒"},Date.now()-1);
  await send("4",{jobId:"missing"});
  await app.waitUntil(()=>receipts.length===4);
  expect(receipts).toEqual(["1-opened","2-opened","3-rejected","4-rejected"]);
  expect(app.shows("text:更早提醒")).toBe(true);
  expect(dismissed()).toBe(0);
  expect(around).toEqual(["待处理提醒","更早提醒"]);
  await send("5",{center:true});
  await app.waitUntil(()=>receipts.length===5);
  expect(receipts[4]).toBe("5-opened");
  expect(app.shows("id:notification-surface")).toBe(true);
 }finally{app.dispose();}
});

for(const mobile of [true,false])test((mobile?"手机":"桌面")+"首包或续订到达时保留通知定位，撤权后移除",async()=>{
 const {app,send,around,ready,receipts,enable}=await workbench([],mobile);
 try{
  await app.waitUntil(ready);
  await send("31",{center:true,jobId:"待处理提醒"});
  await app.waitUntil(()=>around.length>0);
  enable(true);
  await app.waitFor("text:靠泊更新1");
  await app.waitUntil(()=>receipts.length===1);
  expect(app.shows("id:notification-highlight")).toBe(true);
  expect(receipts).toEqual(["31-opened"]);
  enable(true);
  await app.waitFor("text:靠泊更新2");
  expect(app.shows("id:notification-highlight")).toBe(true);
  enable(false);
  await app.waitUntil(()=>!app.shows("text:待处理提醒"));
  expect(app.shows("id:notification-highlight")).toBe(false);
  enable(true);
  await app.waitFor("text:靠泊更新4");
  expect(app.shows("id:notification-highlight")).toBe(false);
  expect(receipts).toEqual(["31-opened"]);
 }finally{app.dispose();}
});

const calendar=(workspaceId:string):Member=>({workspaceId,panelId:"panel"+workspaceId,moduleKey:"calendar",viewKey:"main"});
const route=(entityId:string):NoticeRoute=>({jobId:"event",moduleKey:"calendar",viewKey:"main",detail:{operationKey:"open-event",entityId}});

test("全局缺少目标时只创建一个面板，挂载完成再投递",async()=>{
 const {app,send,ready,receipts,events,opened,selections,changes}=await workbench();
 try{
  await app.waitUntil(ready);
  await send("9",route("first"));await send("10",route("next"));
  await app.waitUntil(()=>receipts.length===2);
  expect(receipts).toEqual(["9-opened","10-opened"]);
  expect(changes()).toBe(1);
  expect(opened).toHaveLength(1);
  expect(events).toEqual([opened[0]+"-first",opened[0]+"-next"]);
  expect(selections).toEqual([]);
 }finally{app.dispose();}
});

test("受保护窗口在前时拒绝激活，不关闭当前层或改选工作区",async()=>{
 const {app,send,ready,receipts,events,opened,selections,changes}=await workbench([calendar("two")]);
 try{
  await app.waitUntil(ready);
  await app.press("id:设置");
  await app.waitFor("id:settings-tab-general");
  await send("8",route("blocked"));
  await app.waitUntil(()=>receipts.length===1);
  expect(receipts).toEqual(["8-rejected"]);
  expect(app.shows("id:settings-tab-general")).toBe(true);
  expect(events.length+opened.length+selections.length+changes()).toBe(0);
 }finally{app.dispose();}
});

test("同视图优先当前工作区，跨工作区已有面板只切换一次，连续激活不重建",async()=>{
 for(const here of [true,false]){
  const {app,send,ready,receipts,events,opened,selections,changes}=await workbench(here?[calendar("two"),calendar("one")]:[calendar("two")]);
  try{
   await app.waitUntil(ready);
   await send("5",route("first"));await send("5",route("first"));await send("6",route("next"));
   await app.waitUntil(()=>receipts.length===2);
   await send("7",route("gone"));await app.waitUntil(()=>receipts.length===3);
   const panel=here?"panelone":"paneltwo";
   expect(receipts).toEqual(["5-opened","6-opened","7-rejected"]);
   expect(events).toEqual(["first","next","gone"].map(id=>panel+"-"+id));
   expect(selections).toEqual(here?[]:["two"]);
   expect(opened).toEqual([panel]);
   expect(changes()).toBe(0);
  }finally{app.dispose();}
 }
});
