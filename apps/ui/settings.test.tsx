import {test,expect,open} from "nsh/test";
import {activeCredentials} from "./assistant";
import {requiresNewKey,validWindow} from "./ProviderManager";
import {externalAgentAvailable} from "./ExternalAgentSettings";
import {selectAvailableModel} from "../../plugins/assistant/src/ModelPicker";
import {displayNameValid,readableNumber,forDevice} from "./AccountSettings";
import {secureAddress,updateSize,validPort} from "./ServiceSettings";
import {hostAppearanceStore} from "./native-appearance";
import {formatLanBytes,readVersionFrames,stageMergeText} from "./SyncSettings";
import {localTime} from "./SettingsControls";
import {settingsTab,tabs} from "./SettingsWindow";
import {installationOptions} from "./ExtensionSettings";
import {formValues} from "./ExtensionUse";
import {marketDocument,safeMarketLink} from "./MarketReadme";

test("分区导航只认六个键，组合输入不抢键",()=>{
 for(const key of ["Tab","Shift"," ","a","Escape","Right","ArrowDownExtra","Process"])expect(settingsTab(2,key,false)).toBe(undefined);
 for(const key of ["Home","End","ArrowUp","ArrowDown","ArrowLeft","ArrowRight"])expect(settingsTab(2,key,true)).toBe(undefined);
 for(const key of ["ArrowUp","ArrowLeft"])expect(settingsTab(0,key,false)).toBe(tabs.length-1);
 for(const key of ["ArrowDown","ArrowRight"])expect(settingsTab(tabs.length-1,key,false)).toBe(0);
 expect(settingsTab(3,"End",false)).toBe(tabs.length-1);
 expect(settingsTab(3,"Home",false)).toBe(0);
});

test("冲突版本接受 64 KiB 分块并跨块解码，拒绝超限和偏移错误",async()=>{
 async function readConflictText(...args:Parameters<typeof readVersionFrames>){
  let text="";
  for await(const frame of readVersionFrames(...args))text+=frame;
  return text;
 }
 const prefix="a".repeat(65535),offsets:number[]=[];
 const result=await readConflictText("file",async offset=>{
  offsets.push(offset);
  return {fileId:"file",offset,size:65538,nextOffset:offset?null:65536,contentBase64:btoa(offset?"\xB8\xAD":prefix+"\xE4")};
 });
 expect(result).toBe(prefix+"中");
 expect(offsets).toEqual([0,65536]);
 const bom=await readConflictText("file",async offset=>({fileId:"file",offset,size:6,nextOffset:offset?null:3,contentBase64:"77u/"}));
 expect(bom).toBe("\ufeff\ufeff");
 for(const [offset,size] of [[0,65537],[1,8193]]){
  const error=await readConflictText("file",async()=>({fileId:"file",offset,size,nextOffset:null,contentBase64:btoa("x".repeat(size))})).catch(reason=>reason.message);
  expect(error).toBe("invalid_version_chunk");
 }
});

test("分块读取长版本，合并凭据支持空正文、跨段表情与完整分支指纹",async()=>{
 const part="a".repeat(65535);
 let count=0;
 for await(const frame of readVersionFrames("file",async offset=>({fileId:"file",size:65*65536,offset,nextOffset:offset===64*65536?null:offset+65536,contentBase64:btoa(part+String.fromCharCode(offset/65536))}))){
  expect(frame===part+String.fromCharCode(count++)).toBe(true);
 }
 expect(count).toBe(65);
 for(const text of ["","a".repeat(4095)+"🌊中文"]){
  let offset=0,joined="",count=0;
  const proof=await stageMergeText(text,"request","heads",async frame=>{
   const input=frame as {chunk:string;upload?:string;offset:string;finish:boolean};
   expect(input.upload).toBe(count?String(count):undefined);
   expect(input.offset).toBe(String(offset));
   expect(input.chunk.length<=16384).toBe(true);
   const raw=atob(input.chunk);
   joined+=new TextDecoder("utf-8",{fatal:true}).decode(Uint8Array.from(raw,c=>c.charCodeAt(0)));
   offset+=raw.length;
   count++;
   const candidate={format:"managed-merge-candidate-v1",ticket:"receipt",bytes:String(offset),sha256:"content",heads:"heads",baseFingerprint:"base"};
   return {requestId:"request",status:"staged",selection:{offset:String(offset),...(input.finish?{candidate}:{upload:String(count)})}};
  });
  expect(joined).toBe(text);
  expect(proof.bytes).toBe(String(new TextEncoder().encode(text).length));
  expect(count).toBe(text?2:1);
 }
 const invalid=await stageMergeText("","request","heads",async()=>({status:"staged",requestId:"request",selection:{offset:"0",candidate:{format:"managed-merge-candidate-v1",ticket:"ticket",bytes:"0",sha256:"hash",heads:"stale",baseFingerprint:"base"}}})).catch(reason=>reason.message);
 expect(invalid).toBe("invalid_version_chunk");
});

test("本地时间按界面语言确定格式",()=>{
 const stamp=new Date(2026,11,20,8,1,2).getTime();
 expect(localTime(stamp,"zh")).toBe("2026年12月20日 08:01");
 expect(localTime(stamp,"en")).toBe("2026-12-20 08:01");
 expect(localTime(stamp,"zh",true).startsWith("2026年12月20日 08:01:02 UTC")).toBe(true);
 expect(localTime("invalid","zh")).toBe("—");
});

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

test("账号编号分组，空间仅匹配非空安装标识",()=>{
 expect(readableNumber("1234567890")).toBe("123 456 7890");
 for(const value of ["","0123456789","123","账户","1234567890A"])expect(readableNumber(value)).toBe("");
 const row={displayName:"Phone",platform:"android",installationId:"a",deviceId:"d",current:false,lastActiveAt:""};
 expect(forDevice(row,"a")).toBe(true);
 expect(forDevice(row,"b")).toBe(false);
 expect(forDevice({...row,installationId:null},"a")).toBe(false);
});
test("共享主题写回与本机偏好隔离",async()=>{
 const writes:string[]=[];
 const store=hostAppearanceStore(()=>({language:"en",mode:"light",theme:"reeflat-default"}),async value=>{writes.push(value);});
 await store.write("shared","globalThemeKey","kestrel-web");
 expect(writes).toEqual(["kestrel-web"]);
 expect(await store.read("windows","language")).toBe("en");
 expect(await store.read("windows","reeflat.appearanceMode")).toBe("light");
});

async function respond(app:Awaited<ReturnType<typeof open>>,trigger:string,response:string){
 const count=app.dialogs().length;
 app.onDialog(request=>request.buttons.includes(response)?response:null);
 if(trigger==="escape")await app.keyboard.press(trigger);
 else await app.press("id:"+trigger);
 await app.waitUntil(()=>app.dialogs().length===count+1);
 expect(app.dialogs()[count].buttons).toContain(response);
 app.onDialog(()=>null);
}

async function settingsApp(width=1280,initial="",recoverPreferences=false,postUpdate?:{outcome:string;targetVersion:string},language:"en"|"zh"="zh",updater?:{snapshot:()=>object;install?:()=>object},market?:(operation:string,input:Record<string,string>&{refresh:boolean})=>Promise<unknown>){
 const writes:unknown[]=[],device:unknown[]=[];
 let versionReads=0;
 const sample={entityId:"sample",title:"海岸",amount:12,revision:1,deletedAt:0};
 let conflict=true;
 const seatTime="2026-12-12T09:32:16Z";
 const seatDevices=[
  {id:"fixture-first-A0001234",displayName:"Reeflat",platform:"android",lastSeenAt:seatTime},
  {id:"fixture-next-A0001234",displayName:"Reeflat",platform:"android",lastSeenAt:seatTime}
 ];
 const recovery=initial.startsWith("resume-"),role=initial.split("-")[1],switching=initial==="switch-race";
 const sync=recovery||initial.startsWith("sync-")||["","pending","retired"].includes(initial);
 const legacy=initial==="sync-retired-storage",moved=initial.startsWith("sync-moved-"),traffic=initial.startsWith("sync-lan");
 const fresh=legacy||["sync-first","sync-weak","sync-strong","sync-strong-dark","sync-join"].includes(initial);
 const bucket=traffic||initial.startsWith("sync-rotate")||["sync-weak","sync-strong","sync-strong-dark","sync-unlock","sync-clean","sync-limited","sync-empty","sync-moved-hub"].includes(initial);
 const local=fresh?"none":bucket?"bucket":"hub",mode=initial==="sync-first"||legacy?"none":moved?bucket?"hub":"bucket":bucket?"bucket":"hub";
 const lan={enabled:false,originBytes:"0",peerBytes:"0",localBytes:"4500",servedBytes:"17179869184",fallbacks:2,handshakeMs:15,queueMs:8};
 const progress={protocol:2,received:3,materialized:2,pendingMaterialization:0,conflicts:initial?0:1,validationFailed:0,pendingSend:0,pendingReceive:0};
 let stage=initial,fail=true,issued=false,resumed=false,switched=false,trust="unset";
 let marketRevision:number|null=null;
 const session={id:"credential",title:"review",approvalMode:"request",external:true,expiresAt:4102444800};
 const review=()=>({role:stage==="retired"?"client":"hub",stage,decisionId:"decision",canManage:stage!=="retired",members:stage==="sealed"?[{deviceId:"peer",platform:"Windows",state:"waiting"}]:[],pending:0,unknown:0,drafts:1,conflicts:0,imports:stage==="done"?[{id:"archive",deviceId:"peer",count:3}]:[]});
 const preferences={id:"pref",revision:4,globalThemeKey:"kestrel-web",workspaceSidebarVisible:true,panelHeadersVisible:true};
 const app=await open("./App.tsx",{width,height:800,clock:market?{}:undefined,fontScale:initial==="market-large"?1.25:1,platform:"windows",host:{params:width<=600?{action:"settings"}:{},handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:false,theme:"kestrel-web",language,mode:initial==="sync-strong-dark"?"dark":"light",spaceName:"Example",spacePath:"D:\\Example\\"+"long path ".repeat(30)}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.preferences":()=>JSON.stringify({minimizeToTray:false,startupBehavior:"restore-last"}),
  "window.zoom":()=>JSON.stringify({value:100}),
  "network.proxy.read":()=>JSON.stringify("auto"),
  "network.status":()=>initial==="agent"?JSON.stringify({local:{port:1024,url:"http://127.0.0.1:1024"}}):"{}",
  "update.snapshot":()=>JSON.stringify({ok:true,result:updater?.snapshot()??{phase:"current",postUpdate}}),
  "update.install":()=>JSON.stringify(updater?.install?.()),
  "application.diagnostics":()=>JSON.stringify({ok:true,result:{version:"2.4.2",edition:"development",system:"system"}}),
  "update.logs":()=>JSON.stringify({ok:true,result:{text:"2026-12-23 verified stable"}}),
  "difference.progress":()=>JSON.stringify(50),
  "difference.upload":()=>JSON.stringify({name:"sample.zip",size:8193,id:"archive"}),
  "extension.upload":(packet:unknown)=>{
   device.push(JSON.parse(String(packet)));
   return JSON.stringify(initial==="cancel-extension"?false:{ticket:"selected"});
  },
  "application.save":(input:unknown)=>{device.push(JSON.parse(String(input)));return "false";},
  "appearance.preference":(input:unknown)=>{device.push(input);return "";},
  command:(packet:unknown)=>{
   const {operationId,input}=JSON.parse(String(packet));
   if(market&&operationId.startsWith("platform.marketplace."))return market(operationId,input).then(result=>JSON.stringify({ok:true,result}));
   if(initial==="config-pages"||initial==="grant-pages"){
    const ok=(result:unknown)=>JSON.stringify({ok:true,result});
    const settings=initial==="config-pages";
    if(operationId==="platform.plugins.list")return ok({items:input.kind==="plugin"?[{
     key:settings?"paper":"files",name:{zh:settings?"纸张设置":"文件授权",en:"Folders"},context:"ctx",kind:"plugin",
     installationId:"fixture",revision:1,version:"1.0.0",enabled:true,bundled:true,installed:true,registered:true,configurable:settings,views:[]
    }]:[]});
    if(operationId==="platform.plugins.configuration.read"){
     device.push(input);
     const start=input.after?Number(input.after.slice(5))+1:input.before?Number(input.before.slice(5))-input.limit:0;
     const fields=Array.from({length:Math.min(input.limit,18-start)},(_,offset)=>{
      const index=start+offset;
      return {key:"field"+index,label:{zh:"选项"+index,en:"Item "+index},kind:"text",group:index<8?"书写":index<16?"阅读":"检索"};
     });
     const values=Object.assign({},...writes.map(entry=>(entry as {values:object}).values));
     return ok({fields,snapshot:{revision:writes.length,requestId:null,values:Object.fromEntries(fields.map(field=>[field.key,values[field.key]??""]))},
      hasPrevious:start>0,hasNext:start+fields.length<18});
    }
    if(operationId==="platform.plugins.configuration.write"){
     writes.push(input);return ok({values:input.values,revision:writes.length,requestId:input.requestId});
    }
    if(operationId==="platform.storage.invoke"&&input.operationId==="files.grants.list"){
     device.push(input.input);
     const start=input.input.cursor==="after-five"?5:0;
     return ok({items:Array.from({length:input.input.limit},(_,index)=>({id:"grant"+(start+index),directory:{path:"目录"+(start+index)},write:false})),
      previousCursor:start?"before-six":null,nextCursor:start?null:"after-five"});
    }
   }
   if(initial==="usage"||initial==="large-usage"){
    const ok=(result:unknown)=>JSON.stringify({ok:true,result});
    if(operationId==="platform.plugins.list")return ok({items:input.kind==="plugin"?[{key:"sample-plugin",name:{zh:"示例插件",en:"Sample"},version:"1.0.0",kind:"plugin",context:"ctx",installationId:"example",revision:1,registered:true,installed:true,enabled:true,bundled:false,views:[],hasCollections:true,calendarSource:true}]:[]});
    if(operationId==="platform.extensions.usage")return ok({collections:[{key:"items",operations:["list","search","aggregate","get","create","update","delete","restore"],fields:{properties:{title:{type:"string"},amount:{type:"integer",minimum:0}},required:["title","amount"]}}],indexes:[{collection:"items",field:"amount",direction:"asc"}],search:[{collection:"items",fields:["title"]}]});
    if(operationId.startsWith("sample-plugin/items-")){
     const action=operationId.slice("sample-plugin/items-".length);
     device.push({action,...input});
     if(initial==="large-usage"&&action==="list"){
      if(input.deleted)return JSON.stringify({ok:false,code:"forbidden"});
      const first=Number(input.cursor??0),count=Math.min(input.limit,10000-first);
      return ok({items:Array.from({length:count},(_,i)=>({...sample,entityId:String(i+first),title:"条目 "+(i+first)})),nextCursor:first+count<10000?String(first+count):null});
     }
     if(action==="list")return ok({items:input.cursor||input.deleted!==!!sample.deletedAt?[]:[sample],nextCursor:input.cursor?null:"more"});
     if(action==="search")return ok({items:sample.title.includes(input.query)?[{entityId:sample.entityId,revision:sample.revision,field:"title",excerpt:sample.title}]:[]});
     if(action==="get")return ok(sample);
     if(action==="aggregate")return ok({totals:{count:1,total:sample.amount}});
     if(action==="outcome")return ok({outcome:"confirmed",requestId:input.requestId});
     writes.push(action);
     if(action==="update"&&conflict){conflict=false;sample.revision++;return JSON.stringify({ok:false,code:"conflict"});}
     Object.assign(sample,input.values,{revision:sample.revision+1,deletedAt:action==="delete"?1:0});
     if(action==="create")return JSON.stringify({ok:false,code:"unknown"});
     return ok({revision:sample.revision});
    }
   }
   if(operationId==="platform.plugins.inspect"){
    device.push(input);
    if(initial==="large-script")return JSON.stringify({ok:false,code:"entry_script_too_large"});
    return JSON.stringify({ok:true,result:{ticket:"verified",key:"coast",name:{zh:"海岸工具",en:"Coast"},context:"ctx",version:"1.0.0",minAppVersion:"0.0.1",installed:false,activationAvailable:true}});
   }
   if(operationId==="platform.plugins.install"){
    writes.push(input);
    return JSON.stringify({ok:true,result:{}});
   }
   if(operationId==="platform.plugins.list"&&initial==="market-grid"&&input.kind==="plugin"){
    const items=["alpha","beta"].map(key=>({key,name:{zh:key,en:key},version:"1.0.0",kind:"plugin",bundled:true,installed:true,enabled:false}));
    return JSON.stringify({ok:true,result:{items}});
   }
   if(operationId==="platform.marketplace.catalog"){
    if(initial==="closed")return JSON.stringify({ok:false,code:"marketplace_unconfigured"});
    const theme=input.kind==="theme",title=theme?"海风主题":"海风记录";
    const listing={key:theme?"sample-theme":"sample-plugin",repository:"sample/market",health:initial==="revoked"?"revoked":"healthy",version:marketRevision===null?"1.0.0":"1.0.1",sha256:"a".repeat(64),expectedRevision:marketRevision,installed:marketRevision!==null,current:marketRevision===1,metadata:{name:{zh:title,en:"Sample"},description:{zh:"说明",en:"Info"},author:"Sample",minAppVersion:"0.0.1",readme:{default:"README.md"},appIcon:"icon.png",requiredFeatures:[]}};
    const items=title.includes(input.query)?[listing]:[];
    if(initial==="market-grid"||initial==="market-large")items.push({...listing,key:"long-entry",metadata:{...listing.metadata,name:{zh:"海上日记",en:"Offshore journal"},description:{zh:"用日记记录风浪与航程。".repeat(7),en:"Keep a log of weather and sailing conditions. ".repeat(4)}}});
    return JSON.stringify({ok:true,result:{context:"ctx",sequence:1,publishedAt:"2026-01-02T00:00:00.000Z",offline:initial==="cached",preview:initial==="market-preview",items}});
   }
   if(operationId==="platform.marketplace.asset")return JSON.stringify({ok:true,result:input.name==="README.md"?{text:"# 海风\n\n![说明](https://tracker.invalid/x)"}:{}});
   if(operationId==="platform.marketplace.install"){
    if(initial==="over-quota")return JSON.stringify({ok:false,code:"market_package_quota"});
    writes.push(input);marketRevision=marketRevision===null?0:1;
    return JSON.stringify({ok:true,result:{}});
   }
   const results:Record<string,unknown>={
    "platform.workspaces.read":{context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences,panels:[]},
    "platform.workspaces.pending":recoverPreferences?[{requestId:"01000000-0000-7000-8000-000000000004",operation:"preferences",createdAt:1,outcome:"unknown"}]:[],
    "platform.workspaces.outcome":{requestId:"01000000-0000-7000-8000-000000000004",operation:"preferences",createdAt:1,outcome:"unknown",input:{preferences}},
    "platform.notifications.settings":{enabled:false,showPreview:true},
    "platform.ui.sidebars.read":{widths:{}},
    "platform.backup.snapshots":{items:[],snapshotsSupported:true},
    "platform.sync.maintenance.read":initial?review():{role:"client",stage:"pending",pending:0,unknown:0,drafts:0,conflicts:0},
    "platform.sync.status.read":progress,
    "platform.sync.bucket.read":{mode,local,kind:bucket?"webdav":"",active:!fresh&&(!recovery||resumed),revoked:recovery&&!resumed,paused:recovery&&!resumed,canHost:true,source:role!=="client"&&local==="hub",empty:fresh,unlock:initial==="sync-unlock"&&!resumed,offline:initial==="sync-offline",moved,legacyRelay:legacy,lan:traffic?lan:undefined,weak:initial==="sync-limited",pending:initial==="sync-waiting",generation:2,revision:4,term:5,memberGen:3,dirty:0,conflicts:progress.conflicts},
    "platform.sync.hosting.read":{role:recovery?role:local==="hub"?"hub":"",configured:!fresh,revoked:recovery&&!resumed,active:!fresh&&(!recovery||resumed),remoteAddress:"",progress},
    "platform.sync.conflicts.list":{items:[{name:"example.md",fileId:"file",fingerprint:"fingerprint",versions:[{transactionId:"local",versionId:"original",size:72<<20,local:true},{transactionId:"remote",size:96<<20,local:false}]}]},
    "platform.sync.conflicts.version":{fileId:"file",size:1,offset:0,nextOffset:null,contentBase64:btoa(input?.transactionId==="local"?"L":input?.transactionId==="remote"?"R":"B")},
    "platform.sync.conflicts.resolve":{requestId:"request",status:"confirmed",published:true},
    "platform.account.status":{signedIn:sync||switching||initial==="seats-active",supported:sync||switching||initial==="guest"||initial.startsWith("seats-"),account:{accountId:"hidden-owner",membershipState:"permanent"},entitlements:sync||switching?["selfHostedMultiDevice"]:[]},
    "platform.account.login.limit.status":initial==="seats-limit"?{devices:seatDevices,limit:2}:null,
    "platform.account.profile.read":{displayName:"Example",accountNo:"1234567890"},
    "platform.account.devices.read":{seatLimit:5,truncated:{sessions:false,workspaceDevices:false},installations:seatDevices.map((seat,index)=>({installationId:seat.id,nameSource:"auto",nameRevision:0,online:true,displayName:switching&&switched&&index===1?"新中枢":seat.displayName,platform:seat.platform,current:index===0,currentHub:switching&&index===(switched?1:0),lastActiveAt:seat.lastSeenAt})),sessions:[],workspaceDevices:[{displayName:"Phone",installationId:seatDevices[1].id,platform:"android",current:false,deviceId:"binding",lastActiveAt:seatTime}]},
    "platform.account.grants.read":{effectiveAccess:{selfHostedSync:{state:"permanent",endsAt:null}},grants:[{entitlementKey:"self_hosted_sync",status:"active",sourceType:"payment",startsAt:seatTime}],redemptions:[]},
    "platform.agent.settings.read":{context:"ctx",state:1,enabled:true},
    "platform.agent.models.list":[{id:"p",name:"Model",revision:1,modelId:"main",keyMask:"••••",baseUrl:"https://example.invalid",timeoutSeconds:45,models:[{id:"main",efforts:["low"]}]}],
    "platform.agent.models.refresh":{models:[{id:"extra"}]},
    "platform.agent.memory.list":input?.id==="m"?{id:"m",revision:1,text:"蓝".repeat(410),enabled:true}:input?.cursor==="m"?{items:[{id:"n",revision:1,text:"另一页",enabled:true}],total:2}:{items:[{id:"m",revision:1,text:"蓝…蓝",enabled:true,hasOriginal:true}],total:2,nextCursor:"m"},
    "platform.agent.sessions.list":{items:issued?[session]:[]},
    "platform.agent.external.issue":{session,token:"sample"},
    "platform.local-api.read":{enabled:initial==="agent",port:1024,state:"current"},
    "platform.local-api.remote-address.read":"",
    "platform.plugins.sync-status":{pendingRequests:[],issues:{}},
    "platform.extensions.trust.status":{context:"ctx",state:trust,value:trust,affected:initial==="extensions"?[{key:"reader",name:{zh:"阅读",en:"Reader"},version:"1.0.0"}]:[]},
    "platform.safety.read":{safeMode:initial==="market-safe"},
    "platform.plugins.api-access.read":{enabled:true,disabledOperations:[],platformOperations:[],plugins:[]},
    "platform.plugins.api-access.operations":[{key:"example.read",safety:"read",description:"Read"}],
    "identity.allocate":"request"
   };
   if(initial==="guest"&&["platform.sync.bucket.read","platform.sync.hosting.read"].includes(operationId))device.push(operationId);
   if(operationId==="platform.backup.maintenance"){
    writes.push(input);
    const busy=initial==="maintenance-busy";
    return JSON.stringify({ok:true,result:{complete:!busy,candidates:3,reclaimableBytes:"4294967296",removed:input.reclaim?2:0,removedBytes:input.reclaim?"4294967296":"0",skipped:1,oldestSeconds:2592000,finishedAt:1750000000000,reason:busy?"busy":""}});
   }
   if(operationId==="platform.sync.bucket.read"&&initial==="sync-check-return"){
    const pending=stage==="sync-check-return";stage="verified";
    return JSON.stringify({ok:true,result:{...results[operationId] as object,mode:pending?"bucket":"hub",local:"bucket",kind:"s3",active:false,paused:true,pending,unconfirmed:pending,moved:!pending}});
   }
   if(operationId==="platform.sync.bucket.read"&&input.scope==="lan"){
    device.push(input);lan.servedBytes="17179873333";
    return JSON.stringify({ok:true,result:{lan}});
   }
   if(operationId==="platform.sync.bucket.change"){
    writes.push(input);
    if(input.action==="rotate"&&initial.startsWith("sync-rotate-"))return JSON.stringify({ok:false,code:initial.slice("sync-rotate-".length)});
    if(input.action==="lan"){
     lan.enabled=input.enabled;
     return JSON.stringify({ok:true,result:{lan}});
    }
    if(input.action==="verify-attachment"){
     if(initial==="sync-lan-empty")return JSON.stringify({ok:false,code:"missing_attachment"});
     const source=lan.enabled?"peerBytes":"originBytes";
     const verified={bytes:"12582912",originBytes:"0",peerBytes:"0",elapsedMs:209,requests:lan.enabled?0:3,storageMs:lan.enabled?0:89};
     verified[source]="12583333";lan[source]=verified[source];
     return JSON.stringify({ok:true,result:{lan,verified}});
    }
    if(["analyze","reclaim"].includes(input.action)){
     const clean=input.action==="reclaim";
     return JSON.stringify({ok:true,result:{complete:true,objects:5,retained:3,candidates:2,owned:initial==="sync-empty"?0:1,removed:clean?1:0,removedBytes:clean?"2048":"0",conditionalDelete:clean}});
    }
    if(input.action==="check"&&initial==="sync-clean")return JSON.stringify({ok:false,code:"bucket_page_too_large"});
    if(input.action==="unlock")resumed=true;
    const result=input.action==="copy"?{spaceId:"example-space",targetDir:"example-directory"}:input.action==="probe"?{strong:initial.startsWith("sync-strong")}:input.action==="preview"?{space:"Shared",updated:1750000000000,revision:4,digest:"root"}:{ok:true};
    return JSON.stringify({ok:true,result});
   }
   if(operationId==="platform.sync.hosting.activate"){
    if(switching&&input.action==="targets"){
     const result=input.target?{selected:true,pending:false,current:switched,generation:"second"}:{generation:"first",pending:false,offline:false,candidates:switched?[]:[{id:seatDevices[1].id,name:"Next"}]};
     return JSON.stringify({ok:true,result});
    }
    writes.push(input);
    if(switching){switched=true;return JSON.stringify({ok:false,code:"hub_selection_changed"});}
    if(initial==="resume-hub-legacy")return JSON.stringify({ok:false,code:"device_restore_unsupported"});
    if(initial==="resume-hub-revoked")return JSON.stringify({ok:false,code:"device_restore_denied"});
    if(initial==="resume-hub-denied")return JSON.stringify({ok:false,code:"device_binding_conflict"});
    resumed=input.action==="resume";
   }
   if(operationId.startsWith("platform.agent.external.")){issued=operationId.endsWith(".issue");writes.push(input);}
   if(["platform.account.login.replace","platform.account.installation.release","platform.account.workspace-device.revoke"].includes(operationId))writes.push({operationId,...input});
   if(operationId==="platform.agent.models.save")writes.push(input);
   if(operationId==="platform.workspaces.preferences"){writes.push(input);Object.assign(preferences,input.preferences);}
   if(operationId==="platform.sync.conflicts.version")versionReads++;
   if(operationId==="platform.sync.maintenance.change"||operationId==="platform.sync.conflicts.resolve")writes.push(input);
   if(initial&&operationId==="platform.sync.maintenance.change"){
    if(input.action==="export")return JSON.stringify({ok:true,result:{id:"archive",path:"archive.zip",size:8193}});
    if(input.action==="seal"&&fail){fail=false;return JSON.stringify({ok:false,code:"conflict"});}
    stage=({seal:"sealed",retire:"cleared",activate:"active",import:"done"} as Record<string,string>)[input.action];
    const result=review();
    if(stage==="cleared")result.stage="sealed";
    if(stage==="done")result.stage="active";
    return JSON.stringify({ok:true,result});
   }
   if(operationId==="platform.local-api.read")device.push("read");
   if(initial==="seats-active"&&operationId==="platform.account.installation.name"){
    writes.push(input);return JSON.stringify({ok:false,code:"installation_name_conflict"});
   }
   if(initial==="seats-active"&&operationId==="platform.account.profile.read")device.push("profile");
   if(operationId==="platform.local-api.configure")writes.push(input);
   if(operationId==="platform.extensions.trust.set"){writes.push(input);trust=input.value;}
   return JSON.stringify({ok:true,result:operationId in results?results[operationId]:{items:[],unreadCount:0}});
  }
 }}});
 if(width>600){const settings=language==="zh"?"id:设置":"id:Settings";await app.waitFor(settings);await app.press(settings);}
 await app.waitFor("id:settings-tab-general");
 return {app,writes,device,versionReads:()=>versionReads};
}
test("Tab 不切分区，系统确认取消后焦点仍在当前设置",async()=>{
 const {app,writes}=await settingsApp(1280,"maintenance");
 try{
  const tab="id:settings-tab-general";
  const surface=app.layout("id:settings-surface")!;
  const backdrop=app.layout("id:dialog-backdrop")!;
  expect(surface.y*2+surface.height).toBe(backdrop.y*2+backdrop.height);
  const fields=app.layout("id:settings-fields-general")!;
  expect(fields.width).toBe(app.layout("id:settings-content-general")!.width);
  expect(fields.width>app.layout("id:settings-surface")!.width*.6).toBe(true);
  for(const key of ["tab","shift+tab","f2"]){
   await app.keyboard.press(key);
   expect(app.accessibility(tab)?.selected).toBe(true);
  }
  await app.press("id:settings-tab-data");
  await app.press("id:分析本机空间");
  await app.waitFor("id:清理过期文件");
  await respond(app,"清理过期文件","取消");
  expect(app.dialogs().at(-1)?.buttons).toEqual(["取消","确认清理"]);
  expect(app.accessibility("id:settings-tab-data")?.selected).toBe(true);
  expect(writes).toEqual([{context:"ctx",reclaim:false}]);
 }finally{app.dispose();}
});
test("本机空间先分析再确认，取消及扫描不完整时不清理",async()=>{
 const {app,writes}=await settingsApp(1280,"maintenance");
 try{
  await app.press("id:settings-tab-data");await app.waitFor("id:分析本机空间");
  expect(writes).toEqual([]);await app.press("id:分析本机空间");
  await app.waitFor("text:候选 3 项 · 可回收 4.0 GiB");
  expect(app.shows("text:最早待处理项已保留 30 天")).toBe(true);
  await respond(app,"清理过期文件","取消");
  expect(writes).toEqual([{context:"ctx",reclaim:false}]);
  await respond(app,"清理过期文件","确认清理");
  await app.waitFor("text:已移除 2 项 · 已释放 4.0 GiB");
  expect(writes).toEqual([{context:"ctx",reclaim:false},{context:"ctx",reclaim:true}]);
  expect(app.shows("id:清理过期文件")).toBe(false);
 }finally{app.dispose();}
 const busy=await settingsApp(1280,"maintenance-busy",false,undefined,"en");
 try{
  expect(busy.app.layout("id:settings-tab-sync")!.width>=192).toBe(true);
  await busy.app.press("id:settings-tab-data");await busy.app.waitFor("id:Analyze local storage");await busy.app.press("id:Analyze local storage");
  await busy.app.waitFor("text:Incomplete scan. Analyze again later.");
  expect(busy.app.shows("text:Some files are in use.")).toBe(true);
  expect(busy.app.shows("id:Remove expired files")).toBe(false);
 }finally{busy.app.dispose();}
});
test("独立存储只清理确认的上传残留，弱存储和无残留时隐藏清理",async()=>{
 for(const initial of ["sync-clean","sync-empty","sync-limited"]){
  const {app,writes}=await settingsApp(1280,initial);
  try{
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");await app.press("id:高级与维护");
   await app.waitFor("id:分析存储空间");await app.scroll("id:sync-detail",1200);await app.press("id:分析存储空间");
   await app.waitFor("text:候选 2 项 · 已确认废弃 "+(initial==="sync-empty"?0:1)+" 项");
   expect(writes).toEqual([{context:"ctx",action:"analyze"}]);
   expect(app.shows("id:清理上传残留")).toBe(initial==="sync-clean");
   if(initial!=="sync-clean")continue;
   await app.scroll("id:sync-detail",1200);expect(writes.length).toBe(1);await respond(app,"清理上传残留","确认清理");await app.waitFor("text:已移除 1 项 · 已释放 2.0 KiB");
   expect(writes).toEqual([{context:"ctx",action:"analyze"},{context:"ctx",action:"reclaim"}]);
   await app.scroll("id:sync-detail",-1200);await app.press("id:立即同步");await app.waitFor("text:同步清单过大。请分批提交。");
  }finally{app.dispose();}
 }
});
test("未登录时仅展示登录卡，不请求中枢与存储配置",async()=>{
 const {app,writes,device}=await settingsApp(1280,"guest");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("id:sync-account");
  expect(app.shows("text:登录 Reeflat")).toBe(true);
  for(const key of ["text:同步冲突","id:维护窗口","id:高级与维护","text:已收到","text:独立存储"])expect(app.shows(key)).toBe(false);
  expect(device).toEqual([]);expect(writes).toEqual([]);
  await app.press("id:sync-account");await app.waitFor("id:登录");
 }finally{app.dispose();}
});
test("首次开启需二次确认密码，已有中枢只请求一次密码",async()=>{
 const {app,writes}=await settingsApp(1280,"sync-first");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("text:数据中枢");await app.press("text:数据中枢");
  await app.waitFor("id:将此设备设为数据中枢");
  expect(app.shows("id:维护窗口")).toBe(false);
  await app.type("id:设置同步密码（至少 8 位）","example-A");
  expect(app.value("id:设置同步密码（至少 8 位）")).toBe("example-A");
  await app.type("id:确认同步密码","example-B");
  expect(app.value("id:确认同步密码")).toBe("example-B");
  await app.waitFor("text:两次输入的同步密码不一致");
  expect(writes).toEqual([]);
 }finally{app.dispose();}
 const join=await settingsApp(1280,"sync-join");
 try{
  await join.app.press("id:settings-tab-sync");await join.app.waitFor("text:Example");await join.app.press("id:sync-space");await join.app.waitFor("id:输入同步密码并加入已有空间");
  expect(join.app.shows("id:确认同步密码")).toBe(false);expect(join.writes).toEqual([]);
 }finally{join.app.dispose();}
});
for(const strength of ["weak","strong","strong-dark"])test("独立存储实测兼容性后才允许预览 "+strength,async()=>{
 const {app,writes}=await settingsApp(1280,"sync-"+strength);
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:服务地址");
  expect(app.shows("id:预览已有空间")).toBe(false);
  await app.type("id:服务地址","https://example.invalid/dav");expect(app.value("id:服务地址")).toBe("https://example.invalid/dav");
  await app.type("id:用户名","sample");await app.type("id:存储服务密码","sample");
  await app.press("id:检测兼容性");
  await app.waitFor("text:"+(strength==="weak"?"仅支持追加恢复，暂不可作为多端主同步":"强兼容 · 支持多端同步"));
  expect(app.shows("id:预览已有空间")).toBe(strength!=="weak");
  expect(writes.length).toBe(1);
  if(strength==="weak"){
   expect(app.viewStyle("id:sync-caution")?.cornerRadii).toEqual([8,8,8,8]);
   return;
  }
  expect(app.spanStyle("text:强兼容 · 支持多端同步").color).toBe(strength==="strong-dark"?"#6ee2a2ff":"#137344ff");
  if(strength==="strong-dark")return;
  await app.scroll("id:sync-detail",1200);await app.type("id:同步密码","example-A");await app.press("id:预览已有空间");
  await app.waitFor("text:Shared");expect(writes.length).toBe(2);
  await app.scroll("id:sync-detail",1200);await app.press("id:确认加入");await app.waitUntil(()=>writes.length===3);
  expect(writes[2]).toEqual({...(writes[1] as object),action:"join",digest:"root"});
 }finally{app.dispose();}
});
test("等待其他设备切换时只能刷新，不能代为续办",async()=>{
 const {app,writes}=await settingsApp(1280,"sync-waiting");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("text:正在完成同步方式切换。");
  expect(app.shows("id:重试")).toBe(false);
  expect(app.shows("id:重新读取")).toBe(true);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});
test("独立存储回迁确认前仅允许重新核对，确认后直接继续",async()=>{
 const {app,writes}=await settingsApp(1280,"sync-check-return");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
  await app.waitFor("id:重新核对");
  expect(app.shows("id:重试")).toBe(false);
  expect(app.shows("id:继续同步")).toBe(false);
  await app.press("id:重新核对");
  await app.waitFor("text:已切换为数据中枢");
  await app.waitFor("id:继续同步");
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});
test("改密与对端重新解锁分别提交，详情默认折叠",async()=>{
 for(const unlock of [false,true]){
  const {app,writes}=await settingsApp(1280,unlock?"sync-unlock":"sync-rotate");
  try{
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");
   expect(app.shows("id:维护窗口")).toBe(false);
   if(unlock){
    await app.waitFor("text:同步密码已更新，请输入新同步密码继续同步");
    await app.type("id:新同步密码","example-B");await app.press("id:继续同步");
    await app.waitFor("text:已连接");
    expect(writes).toEqual([{context:"ctx",action:"unlock",password:"example-B"}]);
   }else{
    await app.press("id:修改同步密码");await app.waitFor("id:当前同步密码");
    await app.type("id:当前同步密码","example-A");await app.type("id:新同步密码","example-B");await app.type("id:确认新密码","example-B");
    expect(writes).toEqual([]);await app.press("id:修改同步密码");await app.waitUntil(()=>writes.length===1);
    expect(writes).toEqual([{context:"ctx",action:"rotate",password:"example-A",nextPassword:"example-B"}]);
   }
  }finally{app.dispose();}
 }
});
test("旧存储只引导新空间，不提供原地接入",async()=>{
 const {app,writes}=await settingsApp(1280,"sync-retired-storage");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
  await app.waitFor("text:旧版存储同步已停用。本机数据已保留。请新建数据空间后重新连接。");
  for(const selector of ["text:独立存储","text:数据中枢","id:继续同步","id:高级与维护"])expect(app.shows(selector)).toBe(false);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});
for(const [code,message] of [
 ["sync_old_password_mismatch","当前同步密码不正确，请重新输入"],
 ["sync_password_updated","同步密码已更新，请输入新同步密码继续同步"],
 ["forbidden","设备或授权尚未获准继续，原记录已保留。"],
 ["bucket_unlock_unavailable","无法验证存储，请检查地址、证书和访问权限。"]
])test("改密失败仅在旧密码明确不符时就近报错并恢复焦点 "+code,async()=>{
 const {app,writes}=await settingsApp(1280,"sync-rotate-"+code);
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:修改同步密码");await app.press("id:修改同步密码");
  await app.type("id:当前同步密码","example-A");await app.type("id:新同步密码","example-B");await app.type("id:确认新密码","example-B");
  await app.press("id:修改同步密码");await app.waitFor("text:"+message);
  expect(writes.length).toBe(1);
  expect(app.shows("text:同步密码不正确，请重新输入")).toBe(false);
  expect(app.shows("text:当前同步密码不正确，请重新输入")).toBe(code==="sync_old_password_mismatch");
  if(code!=="sync_old_password_mismatch")return;
  expect(app.shows("id:sync-caution")).toBe(false);
  await app.keyboard.press("end");await app.keyboard.press("backspace");
  expect(app.value("id:当前同步密码")).toBe("example-");
  expect(app.value("id:确认新密码")).toBe("example-B");
  expect(app.shows("text:"+message)).toBe(false);
 }finally{app.dispose();}
});
for(const language of ["zh","en"] as const)test("移交方向与迁移目标明确 "+language,async()=>{
 const zh=language==="zh";
 for(const initial of ["sync-online","sync-rotate","sync-moved-hub","sync-moved-storage"]){
  const {app,writes}=await settingsApp(1280,initial,false,undefined,language);
  try{
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
   if(initial.startsWith("sync-moved")){
    const hub=initial==="sync-moved-hub";
    await app.waitFor("text:"+(hub?zh?"已切换为数据中枢":"Sync switched to a data hub":zh?"已切换为独立存储":"Sync switched to independent storage"));
    await app.waitFor(zh?"id:继续同步":"id:Continue syncing");
   }else{
    const action=zh?"id:切换同步方式":"id:Switch sync method";
    await app.waitFor(action);await app.press(action);
    if(initial==="sync-rotate")await app.waitFor(zh?"text:将此设备设为新中枢":"text:Make this device the new hub");
    else{
     const prefix=zh?"text:从此中枢切换到 ":"text:Switch from this hub to ";
     await app.waitFor(prefix+"S3");await app.press("text:WebDAV");await app.waitFor(prefix+"WebDAV");
    }
   }
   expect(writes).toEqual([]);
  }finally{app.dispose();}
 }
});
test("局域网流量按原始十进制计数保留精确字节",()=>{
 for(const locale of ["zh","en"] as const){
  const about=locale==="zh"?"约 ":"About ";
  expect(formatLanBytes("0",locale)).toBe("0 B");
  expect(formatLanBytes("1023",locale)).toBe("1,023 B");
  expect(formatLanBytes("1024",locale)).toBe(about+"1.0 KiB · 1,024 B");
  expect(formatLanBytes("4294967296",locale)).toBe(about+"4.0 GiB · 4,294,967,296 B");
  expect(formatLanBytes("9007199254740993",locale,true)).toBe(about+"8.0 PiB\n9,007,199,254,740,993 B");
  expect(formatLanBytes("18446744073709551615",locale,true)).toBe(about+"16.0 EiB\n18,446,744,073,709,551,615 B");
  for(const invalid of [undefined,"","-1","18446744073709551616"])expect(formatLanBytes(invalid,locale)).toBe(locale==="zh"?"未知":"Unknown");
 }
});
test("局域网加速遵守关闭偏好，按需刷新与核验本次字节来源",async()=>{
 const {app,writes,device}=await settingsApp(1280,"sync-lan");
 try{
  const toggle="label:局域网加速",verify="id:核验附件",details="id:高级与维护",content="id:sync-detail";
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor(details);
  expect(app.shows(toggle)).toBe(false);expect(app.shows(verify)).toBe(false);
  await app.press(details);await app.waitFor(toggle);await app.scroll(content,1600);
  expect(app.accessibility(toggle)?.checked).toBe("false");
  for(const value of ["约 16.0 GiB\n17,179,869,184 B","约 4.4 KiB\n4,500 B","15 ms","8 ms","失败回源次数"])expect(app.shows("text:"+value)).toBe(true);
  await app.press("id:刷新统计");await app.waitFor("text:约 16.0 GiB\n17,179,873,333 B");
  expect(device).toEqual([{context:"ctx",scope:"lan"}]);expect(writes).toEqual([]);
  await app.press(verify);await app.waitFor("text:内容一致 · 约 12.0 MiB · 12,582,912 B · 209 ms");await app.waitFor("text:存储读入 约 12.0 MiB · 12,583,333 B · 局域网读入 0 B");
  await app.press(toggle);await app.waitUntil(()=>app.accessibility(toggle)?.checked==="true");
  expect(app.shows("text:内容一致 · 约 12.0 MiB · 12,582,912 B · 209 ms")).toBe(false);
  await app.press(verify);await app.waitFor("text:存储读入 0 B · 局域网读入 约 12.0 MiB · 12,583,333 B");await app.waitFor("text:存储读取 0 次 · 0 ms");
  await app.press(toggle);await app.waitUntil(()=>app.accessibility(toggle)?.checked==="false");
  expect(writes).toEqual([{context:"ctx",action:"verify-attachment"},{context:"ctx",action:"lan",enabled:true},{context:"ctx",action:"verify-attachment"},{context:"ctx",action:"lan",enabled:false}]);
 }finally{app.dispose();}
});
test("核验无可用附件时提示，数据中枢不提供独立存储加速入口",async()=>{
 for(const hub of [false,true]){
  const {app,writes}=await settingsApp(1280,hub?"sync-online":"sync-lan-empty");
  try{
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");await app.press("id:高级与维护");await app.scroll("id:sync-detail",1600);
   expect(app.shows("label:局域网加速")).toBe(!hub);expect(app.shows("id:核验附件")).toBe(!hub);
   if(hub){expect(writes).toEqual([]);continue;}
   await app.press("id:核验附件");await app.waitFor("text:暂无已同步的多块附件可核验。");
   expect(writes).toEqual([{context:"ctx",action:"verify-attachment"}]);
  }finally{app.dispose();}
 }
});
test("取消迁移预检和旧位置离线新建均无副作用",async()=>{
 for(const offline of [false,true]){
  const {app,writes}=await settingsApp(1280,offline?"sync-offline":"sync-online");
  try{
   const action=offline?"id:以本机副本新建空间":"id:切换同步方式";
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor(action);
   if(offline)await respond(app,"以本机副本新建空间","取消");
   else{await app.press(action);await app.waitFor("text:待发送 0 项 · 冲突 0 项");await app.keyboard.press("escape");}
   expect(writes).toEqual([]);
  }finally{app.dispose();}
 }
});
test("确认新建后显示独立空间位置，不重复创建",async()=>{
 const {app,writes}=await settingsApp(1280,"sync-offline");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:以本机副本新建空间");
  await respond(app,"以本机副本新建空间","确认新建独立空间");await app.waitFor("text:example-directory");
  expect(app.shows("id:复制空间标识")).toBe(false);
  expect(app.shows("id:以本机副本新建空间")).toBe(false);
  expect(writes).toEqual([{context:"ctx",action:"copy"}]);
 }finally{app.dispose();}
});
for(const role of ["hub","client"])test("空选不切主，重登后仅显式恢复 "+role,async()=>{
 const {app,writes}=await settingsApp(1280,"resume-"+role);
 try{
  await app.press("id:settings-tab-sync");
  await app.waitFor("text:已登录 2 / 5 台设备");
  expect(app.shows("id:设为数据中枢")).toBe(false);
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
  await app.waitFor("id:重新授权并恢复同步");
  expect(writes).toEqual([]);
  await app.press("id:重新授权并恢复同步");
  await app.waitFor("text:已连接");
  expect(app.shows("id:重新授权并恢复同步")).toBe(false);
  expect(writes).toEqual([{context:"ctx",action:"resume"}]);
 }finally{app.dispose();}
});
for(const [reason,message] of [["denied","账号服务拒绝绑定此空间设备。同步已暂停，本地数据仍保留。"],["legacy","账号服务尚不支持设备恢复。"],["revoked","无法恢复此设备。请核对原账号和设备授权。"]])test("空间设备恢复失败时保留入口 "+reason,async()=>{
 const {app,writes}=await settingsApp(1280,"resume-hub-"+reason);
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
  await app.waitFor("id:重新授权并恢复同步");await app.press("id:重新授权并恢复同步");
  await app.waitFor("text:"+message);
  expect(app.shows("id:重新授权并恢复同步")).toBe(true);
  expect(writes.length).toBe(1);
 }finally{app.dispose();}
});
test("并发切主只读核对新代次且不重发",async()=>{
 const {app,writes}=await settingsApp(1280,"switch-race");
 try{
  await app.press("id:settings-tab-sync");
  await app.waitFor("id:sync-device-1");await app.press("id:sync-device-1");
  await app.waitFor("id:设为数据中枢");await app.press("id:设为数据中枢");
  await app.waitUntil(()=>writes.length===1);
  await app.waitFor("text:新中枢");
  expect(app.shows("id:设为数据中枢")).toBe(false);
  expect(writes.length).toBe(1);
  expect(app.shows("text:中枢状态已变化，请刷新设备列表")).toBe(false);
 }finally{app.dispose();}
});
test("账号加载中可立即切走，页签往返不会重读账号",async()=>{
 const {app,device}=await settingsApp(1280,"seats-active");
 try{
  await app.press("id:settings-tab-sync");
  await app.press("id:settings-tab-network");
  await app.waitFor("id:服务端口");
  await app.press("id:settings-tab-sync");
  await app.waitFor("text:已登录 2 / 5 台设备");
  await app.press("id:settings-tab-general");
  await app.press("id:settings-tab-sync");
  expect(device.filter(key=>key==="profile")).toEqual(["profile"]);
 }finally{app.dispose();}
});
test("满额登录先确认，取消后不退出其他设备",async()=>{
 const {app,writes}=await settingsApp(1280,"seats-limit");
 try{
  await app.press("id:settings-tab-sync");await app.press("id:sync-account");
  await app.waitFor("text:设备上限 2");await app.press("id:接替此设备 >> nth=0");
  await app.keyboard.press("escape");expect(writes).toEqual([]);
 }finally{app.dispose();}
});
test("设备改名冲突重读目录，绝不重发过期修改",async()=>{
 const {app,writes}=await settingsApp(1280,"seats-active");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("id:sync-device-1");
  await app.press("id:sync-device-1");await app.press("id:重命名设备");await app.type("id:设备名称","家用");
  await app.press("id:保存");await app.waitFor("text:设备名已变化，请核对后再改名");
  expect(writes.length).toBe(1);
  const request=writes[0] as {expectedRevision:number;mode:string;installationId:string};
  expect(request.mode).toBe("manual");expect(request.expectedRevision).toBe(0);
  expect(request.installationId).toBe("fixture-next-A0001234");
 }finally{app.dispose();}
});

test("账号子页可返回，编号、购买记录和两种设备权限各自独立",async()=>{
 const {app,writes}=await settingsApp(1280,"seats-active");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");
  expect(app.shows("id:settings-tab-account")).toBe(false);
  await app.press("id:sync-account");await app.waitFor("text:123 456 7890");
  expect(app.shows("text:hidden-owner")).toBe(false);
  await app.keyboard.press("escape");await app.waitFor("id:sync-service");
  await app.press("id:sync-service");await app.waitFor("text:生效中");
  await app.press("id:sync-back");await app.press("id:sync-device-1");
  for(const action of ["撤销对此空间的访问","从账号移除此设备"]){
   await app.waitFor("id:"+action);await respond(app,action,"取消");
   expect(writes).toEqual([]);
  }
 }finally{app.dispose();}
});

test("助理入口按宿主隔离并校验覆盖值、凭据到期和推理档位",()=>{
 expect(externalAgentAvailable({android:true,mobile:true})).toBe(false);
 expect(externalAgentAvailable({android:true,browser:true})).toBe(false);
 expect(externalAgentAvailable({mobile:true})).toBe(false);
 expect(externalAgentAvailable({mobile:true,browser:true})).toBe(true);
 expect(externalAgentAvailable({desktop:true})).toBe(true);
 expect(activeCredentials([{external:true,expiresAt:10},{external:true,expiresAt:11},{expiresAt:12}],10)).toEqual([{external:true,expiresAt:11}]);
 expect(["","0","1","16777216","16777217","-1","2.3","1e2"].map(validWindow)).toEqual([true,false,true,true,false,false,false,false]);
 const model={id:"p",revision:1,name:"Model",baseUrl:"https://example.invalid",modelId:"main",timeoutSeconds:45,keyMask:"••••",models:[{id:"main",efforts:["low","high"]}]};
 expect(requiresNewKey(model,{...model,baseUrl:model.baseUrl+"/v1"})).toBe(true);
 expect(requiresNewKey(model,{...model,name:"other"})).toBe(false);
 expect(selectAvailableModel([model],{providerId:"p",modelId:"main",reasoningEffort:"high"})?.reasoningEffort).toBe("high");
 expect(selectAvailableModel([model],{providerId:"p",modelId:"main",reasoningEffort:"medium"})?.reasoningEffort).toBe(undefined);
});

test("助理管理供应商、配置模型、偏好与更换接口的关闭保护",async()=>{
 const {app,writes}=await settingsApp(1280,"agent");
 try{
  await app.press("id:settings-tab-agent");
  await app.waitFor("id:管理偏好");await app.press("id:管理偏好");
  await app.waitFor("id:新增偏好");await app.waitFor("text:跨设备同步");
  await app.waitFor("text:原文保存在本机。助理和跨设备同步只使用摘要。");
  expect(app.value("id:偏好")).toBe("蓝…蓝");
  await app.press("label:查看原文");
  await app.waitUntil(()=>app.value("id:偏好")==="蓝".repeat(410));
  await app.press("label:下一页偏好");
  await app.waitUntil(()=>app.value("id:偏好")==="另一页");
  await app.press("label:上一页偏好");
  await app.waitUntil(()=>app.value("id:偏好")==="蓝…蓝");
  await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("id:assistant-memory"));
  await app.press("id:管理供应商");await app.waitFor("label:选择测试模型");
  const provider=app.layout("label:供应商配置")!;
  const parent=app.layout("id:settings-surface")!;
  expect(Math.abs(provider.y*2+provider.height-parent.y*2-parent.height)<=1).toBe(true);
  await app.press("label:选择测试模型");await app.waitFor("role:adjustable");
  const sliderY=()=>app.layout("role:adjustable")!.y;
  const anchoredY=sliderY();
  for(const [effort,level] of [["低","1"],["默认","0"]]){
   await app.press("label:"+effort);
   await app.waitUntil(()=>app.accessibility("role:adjustable")?.value===level);
   expect(sliderY()).toBe(anchoredY);
  }
  await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("role:adjustable"));
  await app.press("id:选择模型");
  await app.waitFor("text:extra");await app.press("id:模型设置");await app.waitFor("id:上下文上限");
  const address=app.value("id:接口地址");
  for(const key of ["tab","shift+tab"])for(let round=0;round<12;round++)await app.keyboard.press(key);
  expect(app.value("id:接口地址")).toBe(address);
  await app.compose("id:上下文上限","ni");
  await app.keyboard.press("escape");
  expect(app.shows("id:provider-models")).toBe(true);
  await app.compose("id:上下文上限","");
  await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("id:provider-models"));
  expect(app.shows("id:assistant-provider")).toBe(true);
  await respond(app,"移除供应商","取消");
  expect(app.shows("id:assistant-provider")).toBe(true);
  await app.type("id:接口地址","/changed");await app.waitFor("text:更换 Base URL 后请重新输入或清除密钥");
  await app.keyboard.press("escape");expect(app.shows("id:assistant-provider")).toBe(true);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});

test("外部凭据提示人工批准限制并支持签发与撤销",async()=>{
 const {app,writes}=await settingsApp(1280,"agent");
 try{
  await app.press("id:settings-tab-network");await app.waitFor("text:外部 Agent");
  await app.press("id:外部 Agent");
  await app.waitFor("id:连接名称");
  await app.waitFor("text:HTTP 无法交互批准。需要人工批准时，请使用支持表单交互的 MCP 客户端。");
  await app.type("id:连接名称","review");await app.press("id:生成凭据");
  await app.waitFor("id:撤销授权");await app.press("id:撤销授权");
  await app.waitUntil(()=>!app.shows("id:撤销授权"));
  expect(writes).toEqual([{title:"review",mode:"request"},{id:"credential"}]);
 }finally{app.dispose();}
});

test("凭据名称回车只签发一次并可撤销",async()=>{
 const {app,writes}=await settingsApp(1280,"agent");
 try{
  await app.press("id:settings-tab-network");await app.press("id:外部 Agent");
  await app.type("id:连接名称","   ");await app.keyboard.press("enter");
  expect(writes).toEqual([]);
  await app.type("id:连接名称","keyboard");await app.keyboard.press("enter");
  await app.waitFor("id:撤销授权");await app.keyboard.press("enter");
  await app.press("id:撤销授权");await app.waitUntil(()=>!app.shows("id:撤销授权"));
  expect(writes).toEqual([{title:"keyboard",mode:"request"},{id:"credential"}]);
 }finally{app.dispose();}
});

test("维护决议失败刷新、退役、显式激活与导入二次确认",async()=>{
 const {app,writes}=await settingsApp(1280,"pending");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");await app.press("id:高级与维护");
  await app.waitFor("id:维护窗口");await app.scroll("id:sync-detail",1200);await app.press("id:维护窗口");
  const confirm=async(label:string)=>{
   await app.waitFor("id:"+label);
   await respond(app,label,label);
  };
  await confirm("封存旧版写入");
  await app.waitFor("text:维护状态已改变。请刷新后核对。");
  await confirm("封存旧版写入");
  await confirm("退役设备");
  await confirm("启用 Sync v2");
  await app.waitFor("id:导入差异");
  await respond(app,"导入差异","取消");
  expect(writes.length).toBe(4);
  await confirm("导入差异");
  await app.waitFor("text:待审核 · 3 条差异");
  expect(writes[2]).toEqual({context:"ctx",action:"retire",decisionId:"decision",deviceId:"peer"});
  expect(writes[4]).toEqual({context:"ctx",action:"import",decisionId:"decision",id:"archive"});
 }finally{app.dispose();}
});
test("退役后按回执另存，取消不导入",async()=>{
 const {app,writes,device}=await settingsApp(1280,"retired");
 try{
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");await app.press("id:高级与维护");
  await app.waitFor("id:维护窗口");await app.scroll("id:sync-detail",1200);await app.press("id:维护窗口");
  await app.waitFor("id:导出差异");
  expect(app.shows("id:另存 ZIP")).toBe(false);
  await app.press("id:导出差异");await app.waitFor("id:另存 ZIP");await app.press("id:另存 ZIP");
  await app.waitUntil(()=>device.length>0);
  expect(device[0]).toEqual({kind:"difference",id:"archive"});
  expect(writes).toEqual([{context:"ctx",action:"export"}]);
 }finally{app.dispose();}
});
test("本地升级保留启用态，只有首装提出启用请求",()=>{
 for(const activationAvailable of [true,false]){
  expect(installationOptions({installed:true,activationAvailable,expectedRevision:0})).toEqual({expectedRevision:0});
  expect(installationOptions({installed:false,activationAvailable})).toEqual({enable:activationAvailable});
 }
});
test("宿主集合万条首屏只读邻页，撤权清空可见行",async()=>{
 const {app,device,writes}=await settingsApp(1280,"large-usage");
 try{
  await app.press("id:settings-tab-extensions");await app.waitFor("id:使用");await app.press("id:使用");
  await app.waitFor("text:title · 条目 0   amount · 12");
  await app.scroll("id:collection-window",300);
  await app.waitUntil(()=>device.length>=2);
  expect(device.length<=3).toBe(true);
  expect(app.layout("text:title · 条目 9999   amount · 12")==null).toBe(true);
  await app.scroll("id:collection-window",-600);
  await app.waitFor("id:已删除");await app.press("id:已删除");
  await app.waitFor("text:操作未完成，请核对扩展状态和输入。");
  expect(app.layout("id:collection-window")==null).toBe(true);
  expect(writes).toEqual([]);
  console.log("EXTENSION_USE",JSON.stringify({population:10000,reads:device.length-1,revoked:true}));
 }finally{app.dispose();}
});
test("宿主集合拒绝越界数值、非法枚举与缺失字段",()=>{
 const schema={properties:{qty:{type:"integer",minimum:0},kind:{type:"string",enum:["a","b"]},active:{type:"boolean"},price:{type:"number"}},required:["qty","kind","active"]};
 expect(formValues(schema,{qty:"0",kind:"a",active:false,price:"0.5"}).values).toEqual({qty:0,kind:"a",active:false,price:.5});
 expect(formValues(schema,{qty:"-1",kind:"c",price:"Infinity"}).errors).toEqual(["qty","kind","active","price"]);
});
test("宿主集合分页排序搜索与增删改恢复，不重发未知操作",async()=>{
 const {app,device,writes}=await settingsApp(1280,"usage");
 const press=async(label:string)=>{await app.waitFor("id:"+label);await app.press("id:"+label);};
 try{
  await press("settings-tab-extensions");await press("使用");
  await app.waitUntil(()=>JSON.stringify(device).includes('"cursor":"more"'));await press("统计");await app.waitFor("text:记录数 1 · amount 合计 12");
  await app.press("text:默认顺序");await app.waitFor("text:amount ↑");await app.press("text:amount ↑");
  await press("新建记录");await press("保存记录");await app.waitFor("text:请核对字段值");
  await app.type("id:title","潮汐");await app.type("id:amount","42");await press("保存记录");await press("核对结果");
  await press("编辑");await press("保存记录");await press("重读并放弃修改");await press("保存记录");
  await respond(app,"删除","确认删除");await press("已删除");await app.waitFor("id:恢复");await respond(app,"恢复","确认恢复");await press("返回列表");
  await app.type("id:搜索记录","潮");await press("查找");await app.waitFor("text:title · 潮汐");
  expect(writes).toEqual(["create","update","update","delete","restore"]);
  for(const fragment of ['"cursor":"more"','"orderBy":"amount"','"query":"潮"','"expectedRevision":3','"action":"outcome","requestId":"request"'])expect(JSON.stringify(device).includes(fragment)).toBe(true);
 }finally{app.dispose();}
});
test("集市说明只保留无凭据的 HTTPS 外链，禁用 HTML、图片与笔记解析",()=>{
 for(const url of ["http://test.invalid","javascript:alert(1)","data:text/plain,test","file:///example","reeflat:note","./a","//example.org","https://name:pass@example.org","https://@example.org","https://a:0","https://a/%zz","https://a\\b"])expect(safeMarketLink(url)).toBe(false);
 expect(safeMarketLink("https://example.org/doc?a=1")).toBe(true);
 const rendered=JSON.stringify(marketDocument('<script>alert(1)</script>\n\n<img onerror="bad()">\n\n[[InternalNote]] ![追踪](https://tracker.invalid/p.png) [坏](https://a:b@example.org) [好](https://example.org)'));
 for(const denied of ['"type":"html"','"type":"image"',"reeflat-wiki","tracker.invalid",'"url":"https://a:b'])expect(rendered.includes(denied)).toBe(false);
 expect(rendered.includes("追踪")).toBe(true);
 expect(rendered.includes('"url":"https://example.org')).toBe(true);
});
test("本地扩展仅用选择票据检查，确认后仅提交已验证票据",async()=>{
 const {app,writes,device}=await settingsApp(1280,"extension-file");
 try{
  await app.press("id:settings-tab-extensions");await app.waitFor("id:从本地安装");
  await app.press("id:从本地安装");await app.waitFor("id:确认信任");await app.press("id:确认信任");
  await app.waitFor("id:install-extension");
  expect(device).toEqual([{},{ticket:"selected",kind:"plugin"}]);
  expect(writes.length).toBe(1);
  await app.press("id:安装");
  await app.waitUntil(()=>writes.length===2);
  expect(writes[1]).toEqual({ticket:"verified",kind:"plugin",key:"coast",context:"ctx",enable:true});
 }finally{app.dispose();}
});
test("用户取消选择或入口脚本超限时不提交安装",async()=>{
 for(const initial of ["cancel-extension","large-script"]){
  const {app,writes,device}=await settingsApp(1280,initial);
  try{
   await app.press("id:settings-tab-extensions");await app.press("text:主题");
   await app.press("id:从本地安装");await app.waitFor("id:确认信任");await app.press("id:确认信任");
   await app.waitUntil(()=>device.length>0);
   if(initial==="large-script"){
    await app.waitFor("text:入口脚本超过 1 MiB。请联系作者精简脚本。");
    expect(device[1]).toEqual({ticket:"selected",kind:"theme"});
   }else expect(device).toEqual([{}]);
   expect(app.shows("id:install-extension")).toBe(false);
   expect(writes.length).toBe(1);
  }finally{app.dispose();}
 }
});
test("集市超出审核配额时显示复核途径",async()=>{
 const {app,writes}=await settingsApp(1280,"over-quota");
 try{
  await app.press("id:settings-tab-extensions");await app.press("text:集市");await app.waitFor("id:安装");
  await app.press("id:安装");await app.waitFor("id:确认信任");await app.press("id:确认信任");
  await app.waitFor("text:扩展包超过集市的 64 MiB 限额。请联系集市维护者申请人工复核。");
  expect(writes.length).toBe(1);
 }finally{app.dispose();}
});
test("集市匿名详情、搜索、信任后安装与更新",async()=>{
 const {app,writes}=await settingsApp(1280,"market");
 try{
  await app.press("id:settings-tab-extensions");await app.press("text:集市");
  await app.waitFor("text:海风记录");await app.press("text:海风记录");
  await app.waitFor("id:market-detail");await app.waitFor("text:sample-plugin");
  await app.keyboard.press("escape");
  await app.type("id:搜索集市","空");await app.waitFor("text:没有符合条件的扩展");
  await app.press("text:主题");await app.waitFor("text:海风主题");await app.press("text:插件");await app.waitFor("id:安装");
  expect(writes).toEqual([]);
  await app.press("id:安装");await app.waitFor("id:确认信任");await app.press("id:确认信任");
  await app.waitFor("id:更新至 1.0.1");await app.press("id:更新至 1.0.1");await app.waitFor("id:已安装");
  expect(writes.length).toBe(3);
  expect(writes[2]).toEqual({context:"ctx",key:"sample-plugin",sha256:"a".repeat(64),expectedRevision:0});
 }finally{app.dispose();}
});
test("集市静默检查时可搜索并看详情，换代后保留查询和详情且旧版不可装",async()=>{
 let sequence=1,complete:()=>void=()=>{};
 const held=new Promise<void>(resolve=>complete=resolve),queries:string[]=[];
 const {app,writes}=await settingsApp(1280,"market-change",false,undefined,"zh",undefined,async(operation,input)=>{
  if(operation==="platform.marketplace.asset")return {text:"# 本地详情"};
  if(input.refresh){await held;sequence++;}
  queries.push(input.query!);
  return {context:"ctx",sequence,publishedAt:"2026-01-02T00:00:00.000Z",offline:false,checked:input.refresh,items:[
   {key:"coast",repository:"sample/coast",health:"healthy",sha256:"b"+sequence,version:"1.0."+sequence,expectedRevision:null,metadata:{name:{zh:"航海日志",en:"Sail"},description:{zh:"日志",en:"Log"},author:"Sail",minAppVersion:"0.0.1",readme:{default:"README.md"},requiredFeatures:[]}}
  ]};
 });
 try{
  await app.press("id:settings-tab-extensions");await app.press("text:集市");
  await app.waitFor("text:航海日志");await app.type("id:搜索集市","航海");
  await app.waitUntil(()=>queries.includes("航海"));
  await app.press("text:航海日志");await app.waitFor("id:market-detail");
  complete();await app.waitFor("id:目录已更新");
  expect(app.shows("id:market-detail")).toBe(true);
  await app.keyboard.press("escape");await app.waitFor("text:Sail · 1.0.2");
  expect(queries.at(-1)).toBe("航海");
  expect(writes.length).toBe(0);
 }finally{complete();app.dispose();}
});
test("集市先读本地，滚动百项时只挂载相邻卡片，打开详情才取说明和预览",async()=>{
 const entries=Array.from({length:124},(_,i)=>"coast-"+i);
 const icons:string[]=[],details:string[]=[],requests:boolean[]=[];
 let active=0,concurrent=0,mounted=0,sequence=1;
 let confirm:()=>void=()=>{};
 const verified=new Promise<void>(resolve=>confirm=resolve);
 const {app}=await settingsApp(1280,"long-market",false,undefined,"zh",undefined,async(operation,input)=>{
  if(operation==="platform.marketplace.catalog"){
   requests.push(input.refresh);
   if(input.refresh)await verified;
   const start=input.before?entries.indexOf(input.before)-12:input.after?entries.indexOf(input.after)+1:0;
   const keys=entries.slice(start,start+12);

   const items=keys.map(key=>({key,repository:"sample/"+key,health:"healthy",sha256:key,iconSha256:key,version:"1.0.0",expectedRevision:null,metadata:{name:{zh:key,en:key},description:{zh:"说明",en:"Info"},author:"Sample",minAppVersion:"0.0.1",readme:{default:"README.md"},appIcon:"icon.png",preview:"preview.png",requiredFeatures:[]}}));
   return {context:"ctx",sequence,publishedAt:"2026-01-02T00:00:00.000Z",offline:false,checked:input.refresh,items,next:start+12<entries.length?keys[11]:null,previous:start?keys[0]:null};
  }
  if(input.name==="icon.png"){
   icons.push(input.key);concurrent=Math.max(concurrent,++active);
   await new Promise(resolve=>setTimeout(resolve,8));active--;
  }else details.push(input.name);
  return input.name==="README.md"?{text:"# 集市"}:{image:"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="};
 });
 try{
  await app.press("id:settings-tab-extensions");await app.press("text:集市");
  await app.waitFor("id:market-card-coast-0");
  expect(requests.slice(0,2)).toEqual([false,true]);
  confirm();
  const card=(key:string)=>app.layout("id:market-card-"+key);
  for(let i=0;i<23;i++){
   await app.clock!.runFor(80);
   mounted=Math.max(mounted,app.count("text:说明"));
   if(card("coast-123"))break;
   await app.scroll("id:market-list",1460);
  }
  expect(!!card("coast-123")).toBe(true);
  expect(mounted>0&&mounted<48).toBe(true);
  expect(concurrent>1&&concurrent<=4).toBe(true);
  expect(details).toEqual([]);
  for(let i=0;i<23&&!card("coast-0");i++){
   await app.scroll("id:market-list",-1460);await app.clock!.runFor(80);
  }
  await app.waitFor("id:market-card-coast-0");
  await app.press("text:coast-0");await app.waitFor("id:market-detail");
  await app.waitUntil(()=>details.length===2);
  expect(new Set(icons).size).toBe(icons.length);
  expect(details.sort()).toEqual(["README.md","preview.png"]);
  await app.keyboard.press("escape");
  sequence++;await app.press("id:刷新");
  await app.waitUntil(()=>requests.filter(Boolean).length===2);
  console.log("MARKET_UI "+JSON.stringify({items:entries.length,mounted,concurrent,icons:icons.length,duplicates:0,detailsBeforeOpen:0,details,refreshes:requests.filter(Boolean).length,pages:requests.length}));
 }finally{confirm();app.dispose();}
});
test("扩展与集市按内容槽排列，拉宽设置导航后恢复单列",async()=>{
 const {app,writes}=await settingsApp(1280,"market-grid");
 try{
  await app.press("id:settings-tab-extensions");
  const installed=()=>app.layout("id:extension-card-alpha")!,other=()=>app.layout("id:extension-card-beta")!;
  await app.waitUntil(()=>!!other()&&other().x>installed().x);
  await app.press("text:集市");
  const grid=()=>app.layout("id:market-grid")!,first=()=>app.layout("id:market-card-sample-plugin")!,second=()=>app.layout("id:market-card-long-entry")!;
  await app.waitUntil(()=>!!second()&&second().x>first().x);
  expect([second().y,second().height]).toEqual([first().y,first().height]);
  expect(first().width>=352&&first().height>170).toBe(true);
  await app.drag("role:splitter[settings-nav]",{x:190,y:0});
  await app.waitUntil(()=>grid().width<720&&first().width===grid().width);
  expect(second().y>=first().y+first().height).toBe(true);
  expect(second().height>first().height).toBe(true);
  await app.press("text:已安装");
  await app.waitUntil(()=>!!other()&&other().y>installed().y);
  expect(installed().width).toBe(app.layout("id:extensions-grid")!.width);
  expect(writes).toEqual([]);
 }finally{app.dispose();}
});
test("放大字号时长说明完整增高并保留单列",async()=>{
 const {app}=await settingsApp(1280,"market-large");
 try{
  await app.press("id:settings-tab-extensions");await app.press("text:集市");
  await app.waitFor("id:market-card-long-entry");
  const first=app.layout("id:market-card-sample-plugin")!,second=app.layout("id:market-card-long-entry")!;
  expect(first.width).toBe(app.layout("id:market-grid")!.width);
  expect(second.y>=first.y+first.height&&second.height>first.height).toBe(true);
 }finally{app.dispose();}
});
test("离线、已撤销、只读预览、安全模式与尚未开放时均不提供安装",async()=>{
 for(const [mode,label] of [["cached","只读"],["closed","重试"],["revoked","已撤销"],["market-preview","只读"],["market-safe","安全模式只读"]]){
  const {app,writes}=await settingsApp(1280,mode);
  try{
   await app.press("id:settings-tab-extensions");await app.press("text:集市");
   await app.waitFor("id:"+label);expect(app.shows("id:安装")).toBe(false);expect(writes).toEqual([]);
  }finally{app.dispose();}
 }
});
test("浏览集市无需信任，明示存量影响并允许本机暂停和恢复",async()=>{
 const {app,writes}=await settingsApp(1280,"extensions");
 try{
  await app.press("id:settings-tab-extensions");await app.waitFor("text:集市");await app.press("text:集市");
  await app.waitFor("id:信任");
  expect(app.shows("id:trust-extension")).toBe(false);
  expect(writes).toEqual([]);
  for(const action of ["信任","恢复运行"]){
   await app.press("id:"+action);
   await app.waitFor("text:阅读 · reader · 1.0.0");
   await app.press("id:确认信任");await app.waitFor("id:暂停运行");
   if(action==="信任"){
    await respond(app,"暂停运行","确认暂停");
    await app.waitFor("id:恢复运行");
   }
  }
  expect(writes).toEqual([{context:"ctx",state:"unset",value:"trusted"},{context:"ctx",state:"trusted",value:"paused"},{context:"ctx",state:"paused",value:"trusted"}]);
 }finally{app.dispose();}
});
test("设置窗导航、主题回执、保活草稿与子弹窗关闭",async()=>{
 const {app,writes,device}=await settingsApp();
 try{
  await app.waitUntil(()=>app.layout("id:settings-surface")?.x===140);
  await app.press("id:settings-tab-data");await app.waitFor("id:打开其他空间");
  await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");await app.waitFor("id:高级与维护");await app.press("id:高级与维护");
  await app.waitFor("id:维护窗口");await app.scroll("id:sync-detail",1200);await app.press("id:维护窗口");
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
  await app.waitUntil(()=>!app.shows("id:operation-access"));await app.waitFor("id:前往管理");expect(device).toEqual(["read"]);await respond(app,"escape","继续编辑");
  await app.press("id:settings-tab-network");await app.waitFor("id:服务端口");expect(device).toEqual(["read"]);expect(app.shows("id:保存")).toBe(true);
  expect(writes.length).toBe(1);
  await respond(app,"escape","放弃修改");
  await app.waitUntil(()=>!app.shows("id:settings"));
  expect(writes.length).toBe(1);
 }finally{app.dispose();}
});
test("直接选版只提交凭据，长文本零正文读取",async()=>{
 for(const [choice,transactionId] of [["保留当前版本","local"],["采用来向版本","remote"]]){
  const {app,writes,versionReads}=await settingsApp();
  try{
   await app.press("id:settings-tab-sync");await app.waitFor("text:Example");await app.press("id:sync-space");
   await app.waitFor("id:查看版本");await app.press("id:查看版本");
   await app.waitFor("id:"+choice);await app.press("id:"+choice);
   await app.waitUntil(()=>writes.length===1);
   expect(writes).toEqual([{context:"ctx",requestId:"request",fileId:"file",conflictFingerprint:"fingerprint",transactionId}]);
   expect(versionReads()).toBe(0);
  }finally{app.dispose();}
 }
});

test("设置描述表用同一稳定键定位页面与分组",()=>{
 expect(tabs.map(tab=>tab.key).sort()).toEqual(["about","agent","api","data","extensions","general","network","sync"]);
 expect(new Set(tabs.map(tab=>tab.page)).size).toBe(tabs.length);
 expect(new Set(tabs.map(tab=>tab.group)).size).toBe(4);
 expect(tabs.every(tab=>!!tab.icon&&!!tab.title)).toBe(true);
});

test("设置窗口宽度 780 显示分类，781 并排显示详情",async()=>{
 for(const width of [780,781]){
  const {app}=await settingsApp(width);
  try{
   await app.waitUntil(()=>!!app.layout("id:settings-tab-agent"));
   expect(app.layout("id:settings-tab-agent")!.y>app.layout("id:settings-tab-general")!.y).toBe(true);
   expect(app.accessibility("id:settings-tab-general")?.role).toBe(width===780?"button":"tab");
   const row=app.layout("id:settings-tab-general")!;
   expect(width===780?row.width>=width-80:row.width<width/2).toBe(true);
   if(width===780){
    const agent=app.layout("id:settings-tab-agent")!,extensions=app.layout("id:settings-tab-extensions")!;
    expect(agent.y-row.y-row.height).toBe(0);
    expect(app.layout("id:settings-tab-data")!.y-extensions.y-extensions.height).toBe(16);
   }
   await app.press("id:settings-tab-agent");
   await app.waitFor("id:settings-content-agent");
   expect(app.shows("id:settings-back")).toBe(width===780);
   if(width===780){
    const back=app.layout("id:settings-back")!,title=app.layout("id:settings-heading")!;
    expect([back.width,back.height,title.x-back.x-back.width]).toEqual([32,32,12]);
   }
  }finally{app.dispose();}
 }
});

test("分类与详情逐级返回，宽度变化保留网络草稿且不自动提交",async()=>{
 const {app,writes,device}=await settingsApp(600);
 try{
  await app.press("id:settings-tab-network");
  await app.waitFor("id:服务端口");await app.type("id:服务端口","5");await app.waitFor("id:保存");
  await app.press("id:settings-back");
  await app.waitFor("id:settings-tab-network");await app.press("id:settings-tab-network");
  await app.waitFor("id:保存");
  await app.setViewport(900,800);
  await app.waitUntil(()=>!app.shows("id:settings-back"));
  expect(app.accessibility("id:settings-tab-network")?.selected).toBe(true);
  await app.setViewport(600,800);await app.waitFor("id:settings-back");
  expect(app.shows("id:保存")).toBe(true);
  await app.keyboard.press("escape");await app.waitUntil(()=>!app.shows("id:settings-back"));
  await respond(app,"escape","放弃修改");
  await app.waitUntil(()=>!app.shows("id:settings"));
  expect(writes).toEqual([]);expect(device).toEqual(["read"]);
 }finally{app.dispose();}
});

test("已挂载的设置在异步恢复后显示原待确认偏好",async()=>{
 const {app,writes}=await settingsApp(1280,"",true);
 try{
  await app.waitFor("text:工作区更改 · 1");
  expect(app.shows("text:原更改仍未确认，输入已保留。")).toBe(false);
  await app.press("id:feedback-action");
  await app.waitFor("text:原更改仍未确认，输入已保留。");
  expect(app.shows("id:采用已保存状态")).toBe(false);
  expect(app.shows("id:放弃输入")).toBe(false);
  await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:workspace-review"));
  expect(app.shows("id:settings-tab-general")).toBe(true);
  expect(writes).toHaveLength(0);
 }finally{app.dispose();}
});

const updateOffer={
 edition:"installed",taskId:"download",channel:"stable",
 preferences:{state:"prefs",channel:"stable",frequency:"manual",skippedVersion:""},
 offer:{version:"2.4.2",installable:true,size:97870425,notes:"修复启动问题。"}
};
test("下载进度使用统一单位，真实进度条在操作与更新说明之间",async()=>{
 expect(updateSize(0,0)).toBe("0 / 0 KB");
 expect(updateSize(1,0)).toBe("0 / <0.1 KB");
 expect(updateSize(4096,1024)).toBe("1.0 / 4.0 KB");
 const snapshot=()=>({...updateOffer,phase:"downloading",progress:{receivedBytes:61410017,totalBytes:97870425}});
 const {app}=await settingsApp(1280,"",false,undefined,"zh",{snapshot});
 try{
  await app.press("id:settings-tab-about");await app.waitFor("text:58.6 / 93.3 MB");
  expect(app.shows("text:63%")).toBe(true);
  const button=app.layout("id:取消下载")!,bar=app.layout("role:progressbar")!,notes=app.layout("text:更新说明")!;
  expect(bar.height).toBe(7);
  expect(button.y+button.height<=bar.y&&bar.y+bar.height<=notes.y).toBe(true);
  expect(app.accessibility("id:取消下载")?.disabled).toBe(false);
 }finally{app.dispose();}
});
test("校验和安装期间禁用操作，取消安装返回时恢复就绪",async()=>{
 let phase="verifying";
 const {app}=await settingsApp(1280,"",false,undefined,"zh",{snapshot:()=>({...updateOffer,phase})});
 try{
  await app.press("id:settings-tab-about");
  for(const [next,label] of [["verifying","正在校验…"],["installing","正在安装…"],["handoff","正在安装…"]]){
   phase=next;
   await app.waitFor("id:"+label);
   if(phase==="handoff")await app.waitFor("text:已交给系统安装程序。");
   expect(app.shows("id:下载")).toBe(false);
   expect(app.accessibility("id:"+label)?.disabled).toBe(true);
  }
  phase="ready";await app.waitFor("id:安装");
  expect(app.accessibility("id:检查更新")?.disabled).toBe(false);
 }finally{app.dispose();}
});
test("就绪时显示安装权限提示，安装拒绝后保留操作且立即可重试",async()=>{
 const snapshot=()=>({...updateOffer,phase:"ready",code:"permission"});
 let attempts=0;
 const install=()=>++attempts===1?{ok:true,result:{...snapshot(),code:"update_snapshot_failed"}}:{ok:false,code:"update_installer_failed"};
 const {app}=await settingsApp(1280,"",false,undefined,"zh",{snapshot,install});
 try{
  await app.press("id:settings-tab-about");
  await app.waitFor("text:请在系统设置中允许安装应用，返回后再次点击安装。");
  await app.press("id:安装");await app.waitFor("text:无法创建或验证更新前快照。请检查存储设备后重试安装。");
  await app.press("id:安装");await app.waitFor("text:无法打开系统安装器。请检查安装权限后重试。");
  expect(app.accessibility("id:安装")?.disabled).toBe(false);
  expect(app.accessibility("id:检查更新")?.disabled).toBe(false);
  expect(app.shows("id:下载")).toBe(false);
 }finally{app.dispose();}
});
test("更新结果在真实设置页面显示版本、未完成及安全模式，不显示内部状态",async()=>{
 const cases=[
  ["verified","zh","已更新至 2.4.1。"],
  ["incomplete","en","The update to 2.4.1 did not finish. Check the update log."],
  ["safe_mode_automatic","zh","Reeflat 在更新后自动进入安全模式。目标版本：2.4.1。"],
  ["safe_mode_manual","en","Reeflat started in safe mode as requested. Target version: 2.4.1."],
  ["unrecognized_fixture","zh","无法确认是否已更新至 2.4.1。请查看当前版本和更新记录。"]
 ] as const;
 for(const [outcome,locale,expected] of cases){
  const {app}=await settingsApp(1280,"",false,{outcome,targetVersion:"2.4.1"},locale);
  try{
   await app.press("id:settings-tab-about");
   await app.waitFor("text:"+expected);
   expect(app.shows("text:2.4.1 · "+outcome)).toBe(false);
  }finally{app.dispose();}
 }
});

test("原生关于页可关闭本次提示，预览复制导出包含同一份脱敏更新记录",async()=>{
 const {app,device}=await settingsApp(1280,"",false,{outcome:"incomplete",targetVersion:"2.4.2"});
 try{
  await app.press("id:settings-tab-about");
  await app.waitFor("id:知道了");await app.press("id:知道了");
  await app.waitUntil(()=>!app.shows("id:知道了"));
  await app.press("id:settings-tab-general");await app.press("id:settings-tab-about");
  expect(app.shows("id:知道了")).toBe(false);
  await app.press("id:复制诊断摘要");
  await app.waitUntil(()=>!!app.clipboard()?.includes("近期更新诊断（已脱敏）"));
  const copied=app.clipboard()!;
  expect(copied.includes("软件版本 — 2.4.2")).toBe(true);
  expect(copied.endsWith("近期更新诊断（已脱敏）\n2026-12-23 verified stable")).toBe(true);
  await app.press("id:预览脱敏诊断");await app.waitFor("text:"+copied);
  await app.press("id:diagnostics >> id:导出诊断文件");
  await app.waitUntil(()=>device.some(item=>(item as {content?:string})?.content===copied));
  expect(device.some(item=>(item as {kind?:string})?.kind==="diagnostics")).toBe(true);
 }finally{app.dispose();}
});

test("扩展配置先保存当前分组，再按修订前后取页",async()=>{
 const {app,device,writes}=await settingsApp(1280,"config-pages");
 try{
  await app.press("id:settings-tab-extensions");
  await app.waitFor("id:配置");await app.press("id:配置");await app.waitFor("text:书写");
  expect(app.layout("id:选项8")==null).toBe(true);
  await app.type("id:选项0","留白");
  await app.press("id:下一页");await app.waitFor("text:阅读");
  expect(writes.length).toBe(1);
  const change=writes[0] as {patch:boolean;revision:number;values:Record<string,string>};
  expect(change.patch).toBe(true);expect(change.revision).toBe(0);
  expect(Object.keys(change.values).length).toBe(8);expect(change.values.field0).toBe("留白");
  await app.press("id:下一页");await app.waitFor("text:检索");
  await app.press("id:上一页");await app.waitFor("text:阅读");
  await app.press("id:上一页");await app.waitFor("text:书写");
  expect(app.value("id:选项0")).toBe("留白");
  const reads=(device as {key?:string;limit:number;revision?:number;after?:string;before?:string}[]).filter(request=>request.key==="paper");
  expect(reads.map(request=>[request.limit,request.revision??null,request.after??request.before??null])).toEqual([[8,null,null],[8,1,"field7"],[8,1,"field15"],[8,1,"field16"],[8,1,"field8"]]);
  expect(writes.length).toBe(1);
 }finally{app.dispose();}
});

test("窄窗外部目录授权前后翻页只传签名游标",async()=>{
 const {app,device,writes}=await settingsApp(600,"grant-pages");
 try{
  await app.press("id:settings-tab-extensions");
  await app.waitFor("text:文件授权");await app.press("text:文件授权");
  await app.waitFor("text:目录0");
  expect(app.layout("text:目录5")==null).toBe(true);
  await app.press("id:下一页");await app.waitFor("text:目录5");
  expect(app.layout("text:目录0")==null).toBe(true);
  await app.press("id:上一页");await app.waitFor("text:目录0");
  const reads=(device as {limit?:number;cursor?:string}[]).filter(request=>request.limit===5);
  expect(reads).toEqual([{limit:5},{limit:5,cursor:"after-five"},{limit:5,cursor:"before-six"}]);
  expect(writes.length).toBe(0);
 }finally{app.dispose();}
});
