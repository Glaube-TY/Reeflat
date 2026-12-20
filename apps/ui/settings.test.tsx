import {test,expect,open} from "nsh/test";
import {displayNameValid} from "./AccountSettings";
import {secureAddress,validPort} from "./ServiceSettings";
import {hostAppearanceStore} from "./native-appearance";

test("端口、HTTPS 地址与账号名边界",()=>{
 for(const port of ["1024","65535","0"])expect(validPort(port)).toBe(true);
 for(const port of ["","80","65536","-1","1e4"])expect(validPort(port)).toBe(false);
 expect(secureAddress("https://example.org:8443")).toBe(true);
 expect(secureAddress("http://example.org")).toBe(false);
 expect(secureAddress("https://someone@example.org")).toBe(false);
 expect(displayNameValid("测试 1")).toBe(true);
 expect(displayNameValid("a".repeat(25))).toBe(false);
 expect(displayNameValid("-name")).toBe(false);
});

test("共享主题写回与本机偏好隔离",async()=>{
 const writes:string[]=[];
 const store=hostAppearanceStore(()=>({language:"en",mode:"light",theme:"reeflat-default"}),async value=>{writes.push(value);});
 await store.write("shared","globalThemeKey","kestrel-web");
 expect(writes).toEqual(["kestrel-web"]);
 expect(await store.read("windows","language")).toBe("en");
 expect(await store.read("windows","reeflat.appearanceMode")).toBe("light");
});

async function settingsApp(width=1280){
 const writes:unknown[]=[],device:unknown[]=[];
 const preferences={id:"pref",revision:4,globalThemeKey:"kestrel-web",workspaceSidebarVisible:true,panelHeadersVisible:true};
 const app=await open("./App.tsx",{width,height:800,platform:"windows",host:{params:width<=600?{action:"settings"}:{},handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:false,theme:"kestrel-web",language:"zh",mode:"light",spaceName:"Example",spacePath:"D:\\Example\\"+"long path ".repeat(30)}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.preferences":()=>JSON.stringify({minimizeToTray:false,startupBehavior:"restore-last"}),
  "window.zoom":()=>JSON.stringify({value:100}),
  "network.proxy.read":()=>JSON.stringify("auto"),
  "network.status":()=>"{}",
  "update.snapshot":()=>"{}",
  "appearance.preference":(input:unknown)=>{device.push(input);return "";},
  command:(packet:unknown)=>{
   const {operationId,input}=JSON.parse(String(packet));
   const results:Record<string,unknown>={
    "platform.workspaces.read":{context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences,panels:[]},
    "platform.notifications.settings":{enabled:false,showPreview:true},
    "platform.ui.sidebars.read":{widths:{}},
    "platform.backup.snapshots":{items:[],snapshotsSupported:true},
    "platform.sync.maintenance.read":{role:"client",stage:"pending",pending:0,unknown:0,drafts:0,conflicts:0},
    "platform.sync.relay.read":{},
    "platform.account.status":{signedIn:false},
    "platform.local-api.read":{enabled:false,port:1024,state:"current"},
    "platform.local-api.remote-address.read":"",
    "platform.plugins.sync-status":{pendingRequests:[],issues:{}},
    "platform.safety.read":{safeMode:false},
    "platform.plugins.api-access.read":{enabled:true,disabledOperations:[],platformOperations:[],plugins:[]},
    "platform.plugins.api-access.operations":[{key:"example.read",safety:"read",description:"Read"}],
    "identity.allocate":"request"
   };
   if(operationId==="platform.workspaces.preferences"){writes.push(input);Object.assign(preferences,input.preferences);}
   if(operationId==="platform.sync.maintenance.change")writes.push(input);
   if(operationId==="platform.local-api.read")device.push("read");
   if(operationId==="platform.local-api.configure")writes.push(input);
   return JSON.stringify({ok:true,result:results[operationId]??{items:[],unreadCount:0}});
  }
 }}});
 if(width>600){await app.waitFor("id:设置");await app.press("id:设置");}
 await app.waitFor("id:settings-tab-general");
 return {app,writes,device};
}
test("设置窗导航、主题回执、保活草稿与子弹窗关闭",async()=>{
 const {app,writes,device}=await settingsApp();
 try{
  await app.waitUntil(()=>app.layout("id:settings")?.x===140);
  await app.press("id:settings-tab-data");await app.waitFor("id:打开其他空间");
  await app.press("id:settings-tab-sync");await app.waitFor("id:维护窗口");await app.press("id:维护窗口");
  await app.waitFor("id:导出差异");await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("id:maintenance"));
  expect(writes.length).toBe(0);
  await app.press("id:settings-tab-extensions");
  await app.waitFor("text:主题");await app.press("text:主题");
  await app.waitFor("id:使用");await app.press("id:使用");
  await app.waitUntil(()=>writes.length===1);
  expect(writes).toEqual([{context:"ctx",requestId:"request",preferences:{id:"pref",revision:4,globalThemeKey:"reeflat-default",workspaceSidebarVisible:true,panelHeadersVisible:true}}]);
  expect(device).toEqual([]);
  await app.press("id:settings-tab-network");
  await app.waitFor("id:服务端口");await app.waitFor("text:打开 API 文档");await app.type("id:服务端口","5");await app.waitFor("id:保存");expect(device).toEqual(["read"]);
  await app.press("id:settings-tab-api");expect(device).toEqual(["read"]);
  await app.press("id:settings-tab-network");await app.waitFor("id:服务端口");expect(device).toEqual(["read"]);expect(app.shows("id:保存")).toBe(true);
  await app.press("id:settings-tab-api");await app.waitFor("id:前往管理");await app.press("id:前往管理");
  await app.waitFor("text:example.read");expect(device).toEqual(["read"]);await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:operation-access"));await app.waitFor("id:前往管理");expect(device).toEqual(["read"]);await app.keyboard.press("escape");
  await app.waitFor("id:继续编辑");await app.press("id:继续编辑");
  await app.press("id:settings-tab-network");await app.waitFor("id:服务端口");expect(device).toEqual(["read"]);expect(app.shows("id:保存")).toBe(true);
  expect(writes.length).toBe(1);
  await app.keyboard.press("escape");await app.waitFor("id:放弃修改");await app.press("id:放弃修改");
  await app.waitUntil(()=>!app.shows("id:settings"));
  expect(writes.length).toBe(1);
 }finally{app.dispose();}
});
test("600 宽度使用横向设置导航",async()=>{
 const {app}=await settingsApp(600);
 try{
  await app.waitUntil(()=>!!app.layout("id:settings-tab-agent"));
  expect(app.layout("id:settings-tab-agent")?.y).toBe(app.layout("id:settings-tab-general")?.y);
 }finally{app.dispose();}
});
