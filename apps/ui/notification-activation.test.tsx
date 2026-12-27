import {expect,open,test} from "nsh/test";
import {initialLayout,type Member} from "./workbench";
import type {NoticeRoute} from "./notification-feed";

async function workbench(panels:Member[]=[]){
 const receipts:string[]=[],selections:string[]=[],opened:string[]=[],events:string[]=[];
 const surfaces=new Map<string,unknown>();
 const notice=(jobId:string)=>({jobId,provider:"calendar",status:"accepted",deliveryState:"accepted",fireAt:Date.now(),state:"s",
  payload:{title:{zh:jobId,en:jobId},body:{zh:"",en:""}}});
 let ready=false,activeWorkspaceId="one",changes=0,dismissed=0,allocated=0;
 const app=await open("./App.tsx",{width:1100,height:760,platform:"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:true,language:"zh",mode:"light"}),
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
   if(operation==="platform.workspaces.read")result={context:"context",state:"state",activeWorkspaceId,selectionState:"s"+selections.length,
    workspaces:[{id:"one",name:"甲"},{id:"two",name:"乙"}],preferences:{revision:1,workspaceSidebarVisible:true,panelHeadersVisible:true},panels};
   if(operation==="platform.workspaces.select"){
    activeWorkspaceId=input.workspaceId;selections.push(activeWorkspaceId);
    result={activeWorkspaceId,selectionState:"s"+selections.length,workbenchState:"state"};
   }
   if(operation==="identity.allocate")result="01000000-0000-7000-8000-"+String(++allocated).padStart(12,"0");
   if(operation==="platform.workspaces.pending")result=[];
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
   if(operation.startsWith("platform.events."))result={subscriptionId:"stream",sequence:0,kind:operation.endsWith("subscribe")?"snapshot":"idle",value:[]};
   if(operation==="platform.notifications.dismiss")dismissed++;
   if(operation==="platform.notifications.list"){
    const history=input.feed==="history";
    result={items:input.feed==="upcoming"?[]:[notice(history?input.cursor?"更早提醒":"历史提醒":"待处理提醒")],
     nextCursor:history&&!input.cursor?"next":null,coverageUntil:Date.now(),unreadCount:1,errors:[]};
   }
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 const send=(deliveryId:string,route:NoticeRoute,expiresAt=Date.now()+15000)=>app.host.send("notification.activate",JSON.stringify({deliveryId,route,expiresAt}));
 return {app,send,ready:()=>ready,receipts,selections,opened,events,changes:()=>changes,dismissed:()=>dismissed};
}

test("通知激活按投递号去重，过期或缺少目标拒绝，打开中的中心翻页定位且不标已读",async()=>{
 const {app,send,ready,receipts,dismissed}=await workbench();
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
