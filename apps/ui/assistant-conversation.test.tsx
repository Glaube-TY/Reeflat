import {test,expect,open} from "nsh/test";
import {assistantDestination,assistantDrawerAvailable,shareSurface,shareWorkspace} from "./assistant";
import type {Surface} from "./view-host";
import {approvalFields,approvalPlacement,atLatest,conversationExportName,conversationMarkdown,enteredMarker,limitHistoryName,sendDisclosure,stopLabel,removeMarker} from "../../plugins/assistant/src/AssistantChat";
import {attachmentCandidate,mergePage,messageWindow,permitsAttachments,verifyHistoryMutation} from "../../plugins/assistant/src/conversation";
import type {Action,Confirmation,Message,Session,Snapshot} from "../../plugins/assistant/src/types";

test("内置助理抽屉仅在明确正常模式且插件合格时可用",()=>{
 const builtin={key:"assistant",installed:true,enabled:true,registered:true,available:true,trustedBuiltin:true};
 const normalUntrusted={safe:true,safeMode:false};
 expect(assistantDrawerAvailable(normalUntrusted.safeMode,[builtin])).toBe(true);
 expect(assistantDrawerAvailable(true,[builtin])).toBe(false);
 expect(assistantDrawerAvailable(undefined,[builtin])).toBe(false);
 for(const unavailable of [{installed:false},{enabled:false},{registered:false},{available:false},{trustedBuiltin:false},{key:"other"}]){
  expect(assistantDrawerAvailable(false,[{...builtin,...unavailable}])).toBe(false);
 }
});

test("执行审批字段按原动作类型展示公开信息且不读私有参数",()=>{
 const action={id:"action",title:"合成动作",status:"pending",arguments:"PRIVATE_ARGUMENTS"} as Action;
 expect(approvalFields({...action,planDay:"2031-07-14",priority:"high",projectId:"list"},true)).toBe("2031-07-14 · 高优先级 · 指定清单");
 expect(approvalFields({...action,kind:"journal",planDay:"2031-07-14",mood:"calm"},true)).toBe("日记 · 2031-07-14 · 平静");
 expect(approvalFields({...action,kind:"journal-attachment",planDay:"2031-07-14"},true)).toContain("2031-07-14");
 expect(approvalFields({...action,kind:"capsule",source:"合成出处"},true)).toContain("合成出处");
 expect(approvalFields({...action,kind:"plugin",pluginName:{zh:"合成组件",en:"Fixture"},operation:"create",code:"forbidden"},false)).toBe("Fixture · create · forbidden");
 expect(approvalFields({...action,kind:"plugin"},false)).toBe("");
});

test("会话审批优先锚定回覆，否则锚定原消息，未决早页保留一次",()=>{
 const user:Message={id:"user",role:"user",runId:"same",text:"合成原消息"};
 const reply:Message={...user,id:"reply",role:"assistant",text:"合成正文"};
 const plan:Confirmation={id:"first",sessionId:"local",runId:"same",status:"pending",actions:[]};
 const rows=[plan,{...plan},{...plan,id:"foreign",sessionId:"same-name"},{...plan,id:"external",transport:"http"},{...plan,id:"earlier",runId:"older",status:"unknown"},{...plan,id:"finished",runId:"older",status:"completed"}];
 const before=approvalPlacement([user],rows,"local"),after=approvalPlacement([user,reply],rows,"local");
 expect(before.groups.get("user")?.map(row=>row.id)).toEqual(["first"]);
 expect(after.groups.get("reply")?.map(row=>row.id)).toEqual(["first"]);
 expect(after.groups.has("user")).toBe(false);
 expect(after.earlier.map(row=>row.id)).toEqual(["earlier"]);
 expect([...after.unresolved]).toEqual(["same","older"]);
});
test("补页后的重生成仅就地更新原会话的终态回复",()=>{
 const prior:Message={id:"older-reply",role:"assistant",text:"合成旧版本",version:1,runId:"old"};
 const tail:Message={id:"tail",role:"assistant",text:"合成后续消息",runId:"later"};
 const base:Session={id:"original",title:"合成同名",approvalMode:"request",revision:1,updatedAt:"",messages:[prior,tail]};
 const latest:Session={...base,before:1,revision:2,messages:[tail],runId:"new"};
 const finished:Snapshot={sessionId:base.id,runId:"new",state:"completed",sequence:7,text:"合成新版",regenerateMessageId:prior.id,replyVersion:2,modelLabel:"样例模型"};
 const recovered=mergePage(base,latest,finished);
 expect(recovered.messages).toEqual([{...prior,text:finished.text,modelLabel:finished.modelLabel,version:2,runId:"new"},tail]);
 expect(recovered.before).toBe(undefined);
 for(const snapshot of [{...finished,sessionId:"peer"},{...finished,state:"failed"},{...finished,regenerateMessageId:"not-loaded"},{...finished,runId:"late"}])expect(mergePage(base,latest,snapshot).messages).toEqual([prior,tail]);
 expect(base.messages[0]).toBe(prior);
 expect(mergePage(base,{...latest,before:undefined},finished).messages).toEqual([tail]);
});
test("助理回到最新按原版距底 100px 判定，不等新消息",()=>{
 expect(atLatest(980,480,401)).toBe(true);
 expect(atLatest(980,480,400)).toBe(false);
 expect(atLatest(980,480,0)).toBe(false);
 expect(atLatest(400,480,0)).toBe(true);
});
test("会话导出按角色和公开执行轨迹生成 Markdown 而不串入内部字段",()=>{
 const internal={reasoningContent:"PRIVATE_REASONING",attachmentContents:["PRIVATE_ATTACHMENT"],credentialDigest:"PRIVATE_CREDENTIAL"};
 const document=conversationMarkdown("合成对话",[
  {id:"turn",role:"user",text:"中文𠮷",...internal},
  {id:"reply",role:"assistant",text:"回复\n\n第二段",...internal,steps:[{id:"public",kind:"tool",tool:"plugin_catalog_list",state:"completed",startedAtMs:1,durationMs:10,count:1,hasCount:true,text:"公开描述 [一]",references:[{entityId:"note",pluginKey:"notes",title:"题名[甲]<乙>"}]}]},
 ],true);
 expect(document.startsWith("# 合成对话\n\n## 用户\n\n中文𠮷\n\n## AI 助理")).toBe(true);
 expect(document.includes("公开描述 \\[一\\]")).toBe(true);
 expect(document.includes("> - 题名\\[甲\\]\\<乙\\>")).toBe(true);
 expect(document.endsWith("回复\n\n第二段\n")).toBe(true);
 expect(document.includes("PRIVATE_")).toBe(false);
 expect(conversationExportName("合成：甲/乙","新会话")).toBe("合成：甲 乙.md");
 expect(conversationExportName("","新会话")).toBe("新会话.md");
});
test("会话行名和分组行名遵守不同的旧输入上限，不截断补充字符",()=>{
 const long="𠮷".repeat(65);
 expect(limitHistoryName(long,80)).toBe("𠮷".repeat(40));
 expect(limitHistoryName(long,120)).toBe("𠮷".repeat(60));
 expect(limitHistoryName("甲"+long,80)).toBe("甲"+"𠮷".repeat(39));
});
test("消息双向翻页保留原锚点、活动行和文本选区，窗口有界",()=>{
 const page=(start:number,size=28):Session=>({id:"dialog",title:"",revision:1,approvalMode:"request",updatedAt:"",before:start||undefined,after:start+size<140?start+size:undefined,messages:Array.from({length:size},(_,index)=>({id:"row"+(start+index),text:"",role:"user"}))});
 const tail=page(56,84),anchor=tail.messages[0];
 const previous=messageWindow(tail,page(28),true);
 expect(previous.messages[28]).toBe(anchor);
 expect(previous.messages.length).toBe(84);
 expect(previous.before).toBe(28);
 expect(previous.after).toBe(112);
 expect(messageWindow(tail,page(28),true,["row139"])).toBe(tail);
 expect(messageWindow(previous,page(112),false,["row28","row63"])).toBe(previous);
 const recovered=messageWindow(previous,page(112),false);
 expect(recovered.messages).toEqual(tail.messages);
 expect(recovered.after).toBe(undefined);
 expect(()=>messageWindow(tail,page(27),true)).toThrow("conflict");
});
test("发送范围标出用户授权预览、像素与上下文预算，四种结束状态互异",()=>{
 const row={id:"one",name:"example.txt",size:153600,sent:16384} as const;
 expect(sendDisclosure({...row,reason:"privacy"},true)).toContain("发送开头");
 expect(sendDisclosure({...row,sent:0,reason:"pixels"},true)).toContain("像素");
 expect(sendDisclosure({...row,sent:0,reason:"context"},true)).toContain("上下文");
 expect(new Set(["stop","limit","disconnect","denied"].map(reason=>stopLabel(reason,false))).size).toBe(4);
});
test("历史写入不重放未知结果，确认冲突不读回成成功",async()=>{
 let writes=0,reads=0;
 const write=async()=>{writes++;throw Error("plugin_outcome_unknown");};
 expect(await verifyHistoryMutation(write,async()=>{reads++;return 7;})).toBe(7);
 let reason="";
 try{await verifyHistoryMutation(write,async()=>{reads++;return undefined;},true);}catch(error){reason=(error as Error).message;}
 expect(reason).toBe("plugin_outcome_unknown");
 expect(writes).toBe(1);
 try{await verifyHistoryMutation(async()=>{throw Error("conflict");},async()=>{reads++;return 8;});}catch(error){reason=(error as Error).message;}
 expect(reason).toBe("conflict");
 expect(reads).toBe(2);
});

 test("附件校验元数据，放行四个大文件",()=>{
 const bytes=async()=>new Uint8Array();
 expect(attachmentCandidate({name:"big.txt",size:153600,bytes})?.size).toBe(153600);
 for(const sample of [{name:"about.svg",size:1},{name:"sub/file.txt",size:1},{name:"zero.txt",size:0}])expect(attachmentCandidate({...sample,bytes})).toBe(undefined);
 expect(attachmentCandidate({name:"合成 文本.txt",size:32768,bytes})).toEqual({name:"合成 文本.txt",size:32768,mime:"text/plain"});
 expect(permitsAttachments([],[{size:131072}])).toBe(true);
 expect(permitsAttachments([],[{size:131072},{size:1}])).toBe(true);
 expect(permitsAttachments([],[1,2,3,4].map(size=>({size})))).toBe(true);
});
test("四来源引用沿用既有目标操作，不支持任意插件导航",()=>{
 const expected={notes:"open-source-note",tasks:"open-task",journal:"open-source-entry",capsules:"open-source-capsule"};
 for(const [moduleKey,operationKey] of Object.entries(expected))expect(assistantDestination({pluginKey:moduleKey,entityId:"sample",title:"Synthetic"})).toEqual({moduleKey,viewKey:"main",focus:moduleKey!=="tasks",detail:{entityId:"sample",operationKey}});
 expect(()=>assistantDestination({pluginKey:"files",entityId:"sample",title:"Synthetic"})).toThrow("navigation_unavailable");
});

test("迟到的来源分享不得跨工作区或复用已失效的视图",()=>{
 const stamp={context:"synthetic",activeWorkspaceId:"original",selectionState:"selected"};
 expect(shareWorkspace(stamp)).toBe(shareWorkspace({...stamp}));
 expect(shareWorkspace(stamp)===shareWorkspace({...stamp,activeWorkspaceId:"other"})).toBe(false);
 expect(shareWorkspace(stamp)===shareWorkspace({...stamp,context:"other"})).toBe(false);
 expect(shareWorkspace(stamp)===shareWorkspace({...stamp,selectionState:"changed"})).toBe(false);
 const view:Surface={surfaceId:"source",sessionId:"view-session",generation:1,moduleKey:"notes",viewKey:"main",mount:"mobilePrimary",trustedBuiltin:true,readOnly:false,contentRevision:1};
 expect(shareSurface(view,{...view,contentRevision:2})).toBe(true);
 expect(shareSurface(view,{...view,generation:2})).toBe(false);
 expect(shareSurface(view,{...view,sessionId:"reopened"})).toBe(false);
 expect(shareSurface(view,{...view,readOnly:true})).toBe(false);
 expect(shareSurface(view,{...view,trustedBuiltin:false})).toBe(false);
});

async function fixture(lost=false,attachmentReply?:"missing"|"unconfirmed",enabled=true,compactReply?:"success"|"rejected"|"recover"|"retry",forkFault=false,meterRevision=()=>1,withStop=false,waitingTrace=false,liveTool=false,approvalStub?:"working"|"unknown",holdPrevious?:Promise<void>){
 const calls:{name:string;input:Record<string,unknown>}[]=[],workbench={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Synthetic"}],preferences:{id:"pref",revision:1,globalThemeKey:"",workspaceSidebarVisible:true,panelHeadersVisible:true},panels:[]};
 const reply={id:"reply",role:"assistant",text:"Synthetic newer reply",modelLabel:"Synthetic model",version:2};
 const session={id:"conversation",title:"Synthetic conversation",approvalMode:"request",revision:1,updatedAt:"2026-01-02T00:00:00Z",messages:compactReply||forkFault?[{id:"first",role:"user",text:"Synthetic conversation text"},reply]:[]};
 const other={...session,id:"conversation-other",title:"Synthetic other conversation",updatedAt:"2026-01-01T00:00:00Z"};
 const approval=()=>({id:"synthetic-plan",runId:"synthetic-approval-run",sessionId:session.id,status:approvalStub,actions:[{id:"synthetic-action",title:"Synthetic approval action",kind:"task",status:approvalStub}]});
 const approvalSession={...session,runId:"synthetic-approval-run",messages:[{id:"run-origin",runId:"synthetic-approval-run",role:"user",text:"Synthetic approval origin"}]};
 let elapsed=0,runId=approvalStub?approvalSession.runId:"",counter=0,attachmentReads=0,savedMarker="",mayArrive=false,compactWrites=0,stopped=false,terminalReads=0;
 let draft:Record<string,unknown>={sessionId:"",revision:0,text:"",references:[]};
 let branch:{id:string;forkSource:string;forkMessage:string}|undefined,branchReads=0;
 const marker=()=>savedMarker?[{id:savedMarker,before:1,coveredTurns:1,tokensBefore:260,tokensAfter:135,summary:"Synthetic persisted compaction"}]:[];
 const context=()=>({revision:1,contextWindow:8192,inputWindow:7168,usedTokens:savedMarker?135:260,systemTokens:40,toolTokens:34,historyTokens:savedMarker?0:140,recentTokens:46,summaryTokens:savedMarker?15:0,percent:4,canCompact:!!compactReply&&!savedMarker,markers:marker()});
 const snapshot=(text="",state="running")=>({runId,sessionId:session.id,state,sequence:0,text,...(liveTool?{steps:[{id:"public",kind:"tool",tool:"notes_read",state:"completed",startedAtMs:1,durationMs:12,count:1,hasCount:true}]}:{})});
 const app=await open("./App.tsx",{width:1100,height:760,platform:"windows",clock:holdPrevious?{}:undefined,host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:true,safeMode:false,language:"en",mode:"light",spaceName:"Synthetic"}),
  "attachment.pick":()=>JSON.stringify([{name:"sample.txt",size:"70112",hash:"f".repeat(64),ticket:"local-selection"}]),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  "window.retire":()=>true,
  command:(packet:unknown)=>{
   const {id,operationId:name,input}=JSON.parse(String(packet));calls.push({name,input});
   const base:Record<string,unknown>={
    "system.status":{},"platform.workspaces.pending":[],"platform.workspaces.read":workbench,"platform.plugins.list":{items:[{key:"assistant",name:{zh:"助理",en:"Assistant"},installed:true,bundled:true,enabled:true,trustedBuiltin:true,registered:true,available:true,views:[{key:"main",title:{zh:"助理",en:"Assistant"},hosts:["desktopCanvas"],available:true}]}]},
    "platform.safety.read":{},"platform.ui.sidebars.read":{widths:{}},"platform.notifications.list":{items:[],unreadCount:0},
    "platform.agent.settings.read":{enabled,state:1,context:"ctx",selection:{providerId:"model",modelId:"synthetic"},plugins:[]},
    "platform.agent.models.list":[{id:"model",name:"Synthetic",modelId:"synthetic",models:[{id:"synthetic"}]}],
    "platform.agent.sessions.list":approvalStub?[approvalSession]:compactReply||forkFault?[session,other]:[],"platform.agent.groups.list":[],"platform.agent.confirmations.list":approvalStub?[approval()]:[],"platform.agent.context.read":{...context(),revision:meterRevision()},
    "platform.agent.references.search":{items:[{pluginKey:"notes",entityId:"source-item",title:"Synthetic note"}]},
    "platform.agent.sessions.create":session,
    "platform.agent.sessions.read":approvalStub?approvalSession:input.id===other.id?other:{...session,contextMarkers:marker()},
    "platform.agent.sessions.reply-version":{...reply,text:"Synthetic original reply",modelLabel:"Synthetic old model",version:1},
   };
   let result=base[name];
   if(holdPrevious&&name==="platform.agent.sessions.read"){
    runId="active";
    const start=input.before!==undefined?input.before-28:input.after??112;
    const messages=Array.from({length:28},(_,index)=>({id:"history-"+(start+index),role:"user",text:"History "+(start+index)}));
    result={...session,runId,messages,before:start||undefined,after:start<112?start+28:undefined};
    if(input.before===112)return holdPrevious.then(()=>JSON.stringify({id,ok:true,result}));
   }
   if(name==="platform.agent.sessions.list"&&input.window){
    const group={id:"group-a",name:"Synthetic group",revision:1,count:1,createdAt:"",updatedAt:""};
    const member={...session,groupId:group.id};
    const items=input.archived?[]:input.folded?.includes(group.id)?[group,other]:[group,member,other];
    result={items,archivedCount:0};
   }
   if(name==="platform.agent.sessions.search")result={items:input.query==="other"?[other]:[]};
   if(name==="identity.allocate")result="allocated-"+ ++counter;
   if(name==="platform.agent.sessions.fork"&&forkFault){
    branch={id:input.branchId,forkSource:input.id,forkMessage:input.messageId};
    return JSON.stringify({id,ok:false,code:"plugin_outcome_unknown"});
   }
   if(name==="platform.agent.sessions.read"&&branch&&input.id===branch.id){
    result={...session,...branch,title:"Synthetic independent branch",messages:[]};
   }
   if(name==="platform.agent.draft.read"){
    if(branch&&input.id===branch.id){
     if(branchReads++===0)return JSON.stringify({id,ok:false,code:"forbidden"});
     return JSON.stringify({id,ok:true,result:{sessionId:branch.id,revision:1,text:"Synthetic branch draft",references:[]}});
    }
    if(attachmentReply==="unconfirmed"&&draft.attachments&&attachmentReads++===0)return JSON.stringify({id,ok:false,code:"plugin_outcome_unknown"});
    result=input.id===draft.sessionId?draft:{sessionId:input.id,revision:0,text:"",references:[]};
   }
   if(name==="platform.agent.draft.save"){draft={...input,revision:input.revision+1};result=draft;}
   if(name==="platform.agent.draft.attach"){
    const end=input.ticket==="local-selection"?70112:input.offset+atob(input.contentBase64).length;
    if(end===input.attachment.size){
     draft={...draft,revision:Number(draft.revision)+1,attachments:[...((draft.attachments??[]) as object[]),input.attachment]};
     if(attachmentReply==="unconfirmed")return JSON.stringify({id,ok:false,code:"plugin_outcome_unknown"});
     result={nextOffset:end,...(attachmentReply==="missing"?{}:{draft})};
    }else result={nextOffset:end};
   }
   if(name==="platform.agent.context.compact"){
    compactWrites++;
    if(compactReply==="rejected")return JSON.stringify({id,ok:false,code:"conflict"});
    if(compactReply==="success"||compactReply==="retry"&&compactWrites>=2){savedMarker=input.requestId;result=context();}
    else return JSON.stringify({id,ok:false,code:"plugin_outcome_unknown"});
   }
   if(name==="platform.agent.sessions.read"&&mayArrive&&input.id===session.id){
    savedMarker=String(calls.find(row=>row.name==="platform.agent.context.compact")?.input.requestId??"");
    result={...session,contextMarkers:marker()};
   }
   if(name==="platform.agent.run.start"){
    runId=input.requestId;
    if(draft.text!==input.input||input.draftRevision!==draft.revision||input.expectedApproval!=="request")return JSON.stringify({id,ok:false,code:"invalid_argument"});
    if(lost)return JSON.stringify({id,ok:false,code:"plugin_outcome_unknown"});
    result=snapshot();
   }
   if(name==="platform.agent.confirmations.check"&&approvalStub)result=approval();
   if(name==="platform.agent.run.events"){
    elapsed++;
    result={snapshot:approvalStub?{...snapshot("","awaiting-confirmation"),confirmationId:"synthetic-plan"}:stopped?{...snapshot("same sequence replaced","cancelled"),sequence:1}:snapshot(liveTool?"Public update "+elapsed:elapsed<=1?"first update":"same sequence replaced",waitingTrace&&elapsed>1?"awaiting-confirmation":"running"),events:[]};
   }
   if(name==="platform.agent.run.cancel"){stopped=withStop;result=true;}
   if(name==="platform.agent.sessions.read"&&stopped){
    if(++terminalReads===1)return JSON.stringify({id,ok:false,code:"forbidden"});
    result={...session,messages:[{...reply,runId,text:"same sequence replaced"}]};
   }
   return JSON.stringify({id,ok:true,result:result??{}});
  }
 }}});
 return {app,calls,exposeCompaction:()=>{mayArrive=true;}};
}
test("助理原生消息窗在活动回复期间前插保位，离底不追随，返回尾部继续显示活动流",async()=>{
 let release!:()=>void;
 const held=new Promise<void>(resolve=>release=resolve);
 const {app,calls}=await fixture(false,undefined,true,"success",false,()=>1,false,false,true,undefined,held);
 const feed="id:assistant-feed",live="id:assistant-live-reply";
 const samples=()=>Array.from({length:28},(_,index)=>"id:assistant-user-turn-history-"+(112+index)).flatMap(id=>{
  const frame=app.layout(id);
  return frame&&!frame.clipped?[{id,y:frame.y}]:[];
 });
 const ticks=()=>calls.filter(row=>row.name==="platform.agent.run.events").length;
 const reads=()=>calls.filter(row=>row.name==="platform.agent.sessions.read");
 const clock=app.clock!;
 try{
  await app.press("label:AI assistant");
  await clock.runFor(500);
  expect(app.layout(live)?.clipped).toBe(false);
  await app.wheel(feed,{x:0,y:-5000});
  await clock.runFor(240);
  expect(reads().some(row=>row.input.before===112)).toBe(true);
  const visible=samples();
  expect(visible.length>0).toBe(true);
  const {id:anchor,y:before}=visible[Math.floor(visible.length/2)]!,count=ticks();
  release();
  await clock.runFor(800);
  expect(ticks()>count+1).toBe(true);
  const after=app.layout(anchor)?.y;
  expect(typeof after==="number"&&Math.abs(after-before)<=1).toBe(true);
  expect(app.layout(live)?.clipped).toBe(true);
  await app.wheel(feed,{x:0,y:-160});
  await clock.runFor(240);
  expect(app.layout("id:assistant-user-turn-history-111")?.clipped).toBe(false);
  await app.press("label:Jump to latest");
  await clock.runFor(500);
  expect(app.layout(live)?.clipped).toBe(false);
  console.log("AGENT_FEED",JSON.stringify({before,after,delta:Math.abs(after!-before),ticks:ticks(),active:true,reads:reads().length,prepended:111,jump:true}));
 }finally{release();app.dispose();}
});
test("真实工作台入口挂载，确认草稿后仅写一次发送，同序号替换",async()=>{
 const {app,calls}=await fixture();
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","controlled message");
  await app.press("label:Send");
  await app.waitFor("text:same sequence replaced");
  expect(app.texts().some(text=>text==="first update")).toBe(false);
  expect(calls.filter(call=>call.name==="platform.agent.run.start").length).toBe(1);
  expect(calls.findIndex(call=>call.name==="platform.agent.draft.save")).toBeLessThan(calls.findIndex(call=>call.name==="platform.agent.run.start"));
  expect(calls.some(call=>call.name==="platform.agent.run.events"&&call.input.afterSeq===0)).toBe(true);
 }finally{app.dispose();}
});
test("停止仅写一次，终态历史首次读失败仍重读，保留已显示片段",async()=>{
 const {app,calls}=await fixture(false,undefined,true,undefined,false,()=>1,true);
 try{
  await app.press("label:AI assistant");await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","synthetic stop stage");
  await app.press("label:Send");await app.waitFor("text:same sequence replaced");
  await app.press("label:Stop");await app.waitFor("id:assistant-reply-model");
  expect(app.texts().filter(text=>text==="same sequence replaced").length).toBe(1);
  const start=calls.find(call=>call.name==="platform.agent.run.start")!;
  const stops=calls.filter(call=>call.name==="platform.agent.run.cancel");
  expect(stops.map(call=>call.input.runId)).toEqual([start.input.requestId]);
  const reads=calls.slice(calls.indexOf(stops[0])+1);
  expect(reads.filter(call=>call.name==="platform.agent.run.events").length>=2).toBe(true);
  expect(reads.filter(call=>call.name==="platform.agent.sessions.read").length).toBe(2);
 }finally{app.dispose();}
});
test("活动时间线手动收起在同序号快照到达后保持",async()=>{
 const {app}=await fixture(false,undefined,true,undefined,false,()=>1,false,false,true);
 try{
  await app.press("label:AI assistant");await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","synthetic public timeline");await app.press("label:Send");
  await app.waitFor("text:Read note");
  await app.press("id:assistant-execution-toggle");
  const updates=app.texts().find(text=>/^Public update \d+$/.test(text));
  const latest=Number(updates?.split(" ").at(-1)??0)+2;
  await app.waitFor("text:Public update "+latest);
  expect(app.texts().includes("Read note")).toBe(false);
  await app.press("id:assistant-execution-toggle");await app.waitFor("text:Read note");
 }finally{app.dispose();}
});
test("进入待批准状态仍保留公开的已有片段",async()=>{
 const {app}=await fixture(false,undefined,true,undefined,false,()=>1,false,true);
 try{
  await app.press("label:AI assistant");await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","synthetic waiting trace");await app.press("label:Send");
  await app.waitFor("text:same sequence replaced");
  expect(app.texts().filter(text=>text==="same sequence replaced").length).toBe(1);
 }finally{app.dispose();}
});
test("发送回包不确定先查询原 requestId，绝不重发",async()=>{
 const {app,calls}=await fixture(true);
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","one write");
  await app.press("label:Send");
  await app.waitFor("text:same sequence replaced");
  const writes=calls.filter(call=>call.name==="platform.agent.run.start");
  expect(writes.length).toBe(1);
  expect(calls.some(call=>call.name==="platform.agent.run.events"&&call.input.runId===writes[0].input.requestId)).toBe(true);
 }finally{app.dispose();}
});

test("分支写入回包缺失且首次草稿读失败时，同一消息只回查原分支",async()=>{
 const {app,calls}=await fixture(false,undefined,true,undefined,true);
 try{
  await app.press("label:AI assistant");await app.waitFor("text:Synthetic conversation text");
  await app.press("label:Edit in a new branch");
  await app.waitFor("text:Could not open the branch. Retry to check the original branch.");
  expect(app.value("id:assistant-input")).toBe("");
  await app.press("label:Edit in a new branch");await app.waitFor("text:Synthetic independent branch");
  expect(app.value("id:assistant-input")).toBe("Synthetic branch draft");
  const writes=calls.filter(row=>row.name==="platform.agent.sessions.fork");
  expect(writes.length).toBe(1);
  expect(writes[0].input.id).toBe("conversation");
  expect(writes[0].input.messageId).toBe("first");
  expect(calls.filter(row=>row.name==="platform.agent.draft.read"&&row.input.id===writes[0].input.branchId).length).toBe(2);
  expect(calls.some(row=>row.name==="platform.agent.run.start"||row.name==="platform.agent.draft.save")).toBe(false);
 }finally{app.dispose();}
});

test("输入标记按原光标定位中文、替换选区及后缀；斜杠只在空白前缀后触发",()=>{
 const selected=enteredMarker("甲原乙","甲@乙",{start:1,end:2});
 expect(selected).toEqual({text:"甲@乙",offset:1,symbol:"@"});
 expect(removeMarker("甲@乙",selected)).toBe("甲乙");
 expect(removeMarker("甲@乙改",selected)).toBe("甲@乙改");
 expect(enteredMarker("😀前后","😀前@后",{start:3,end:3})?.offset).toBe(3);
 expect(enteredMarker("前\n后","前\n/后",{start:2,end:2})).toBe(undefined);
 expect(enteredMarker("  后","  /后",{start:2,end:2})?.offset).toBe(2);
});

test("工作台键盘打开助理后直接输入，首次 Escape 关闭抽屉",async()=>{
 const {app}=await fixture();
 try{
  await app.waitFor("label:AI assistant");
  await app.keyboard.press("alt+a");
  await app.waitFor("id:assistant-input");
  await app.keyboard.press("x");
  await app.waitUntil(()=>app.value("id:assistant-input")==="x");
  await app.keyboard.press("escape");
  await app.waitUntil(()=>!app.shows("id:assistant-input"));
 }finally{app.dispose();}
});

test("通过工作台输入栏中间加入中文引用，保留后缀和普通文本粘贴",async()=>{
 const {app,calls}=await fixture();
 try{
  await app.press("label:AI assistant");await app.waitFor("id:assistant-input");
  const input="id:assistant-input";
  await app.type(input,"甲乙");
  await app.keyboard.press("left");
  await app.keyboard.press("shift+2");
  await app.waitFor("label:Synthetic note");
  await app.press("label:Synthetic note");
  expect(app.value(input)).toBe("甲乙");
  await app.paste(input,{text:"合成文本"});
  expect(app.value(input)).toContain("合成文本");
  await app.keyboard.press("shift+enter");
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
  await app.keyboard.press("enter");
  await app.waitFor("text:same sequence replaced");
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(1);
 }finally{app.dispose();}
});

test("模型未启用仍可将附件放入草稿；末片回包缺失则查原稿、不重发",async()=>{
 const {app,calls}=await fixture(false,"missing",false);
 try{
  await app.press("label:AI assistant");await app.waitFor("id:assistant-input");
  await app.type("id:assistant-input","合成正文");
  await app.press("label:Add attachments");await app.waitFor("label:Remove attachment sample.txt");
  const writes=calls.filter(row=>row.name==="platform.agent.draft.attach");
  expect(writes.map(row=>[row.input.offset,row.input.ticket,"contentBase64" in row.input])).toEqual([[0,"local-selection",false]]);
  expect(calls.slice(calls.indexOf(writes[0])+1).some(row=>row.name==="platform.agent.draft.read"&&row.input.id==="")).toBe(true);
  expect(app.value("id:assistant-input")).toBe("合成正文");
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
 }finally{app.dispose();}
});

test("四个空态快捷提示中拆任务可在未配置时追加草稿，不启动模型",async()=>{
 const {app,calls}=await fixture(false,undefined,false);
 try{
  await app.press("label:AI assistant");
  await app.waitFor("label:Break down a task");
  expect(app.count("id:assistant-quick-prompts")).toBe(1);
  await app.type("id:assistant-input","Synthetic prefix");
  await app.press("label:Break down a task");
  expect(app.value("id:assistant-input")).toBe("Synthetic prefix\n\nHelp me break this task into actionable steps.");
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
 }finally{app.dispose();}
});

test("上下文旧修订不显示；重读同一个会话当前修订才显示实际用量",async()=>{
 let revision=0;
 const {app,calls}=await fixture(false,undefined,true,"success",false,()=>revision);
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-context-meter");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.context.read"&&row.input.id==="conversation"));
  await app.press("id:assistant-context-meter");
  await app.waitFor("text:Measuring usage…");
  expect(calls.filter(row=>row.name==="platform.agent.context.compact").length).toBe(0);
  revision=1;
  await app.keyboard.press("escape");
  await app.press("id:assistant-context-meter");
  await app.waitFor("text:260 / 7.2k used · 4%");
  expect(calls.filter(row=>row.name==="platform.agent.context.compact").length).toBe(0);
 }finally{app.dispose();}
});

test("/compact 的 Enter 写入原会话压缩操作，成功才清对应命令",async()=>{
 const {app,calls}=await fixture(false,undefined,true,"success");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-context-meter");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.context.read"&&row.input.id==="conversation"));
  await app.type("id:assistant-input","/compact");
  await app.submit("id:assistant-input");
  await app.waitUntil(()=>calls.filter(row=>row.name==="platform.agent.context.compact").length===1);
  await app.waitUntil(()=>app.value("id:assistant-input")==="");
  const operation=calls.find(row=>row.name==="platform.agent.context.compact")!;
  expect(operation.input.id).toBe("conversation");
  expect(operation.input.expectedRevision).toBe(1);
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
 }finally{app.dispose();}
});

test("历史窗按组折叠后查询，首屏保留分组外会话",async()=>{
 const {app,calls}=await fixture(false,undefined,true,"success");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-input");
  await app.press("label:Switch conversation");
  await app.waitFor("id:assistant-history-list");
  await app.waitFor("id:history-row-conversation");
  await app.press("id:history-row-group-a");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.sessions.list"&&row.input.window&&Array.isArray(row.input.folded)&&row.input.folded.includes("group-a")));
  await app.waitUntil(()=>!app.shows("id:history-row-conversation"));
  expect(app.shows("id:history-row-conversation-other")).toBe(true);
  await app.type("id:Search conversations","other");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.sessions.search"&&row.input.query==="other"&&row.input.window));
  await app.waitFor("id:history-row-conversation-other");
  expect(app.shows("id:history-row-group-a")).toBe(false);
 }finally{app.dispose();}
});

test("压缩拒绝保留正文字段、控制切换与键盘分流",async()=>{
 const {app,calls}=await fixture(false,undefined,true,"rejected");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-context-meter");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.context.read"&&row.input.id==="conversation"));
  await app.type("id:assistant-input","/compact");
  await app.submit("id:assistant-input");
  await app.waitFor("text:Compaction failed. Try again.");
  expect(app.value("id:assistant-input")).toBe("/compact");
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
  await app.keyboard.press("escape");
  await app.press("label:Switch conversation");
  await app.waitFor("label:Synthetic other conversation");await app.press("label:Synthetic other conversation");
  await app.waitUntil(()=>app.value("id:assistant-input")==="");
 }finally{app.dispose();}
});

test("丢压缩回包后核对原会话、原标记，迟到后不再发写请求",async()=>{
 const {app,calls,exposeCompaction}=await fixture(false,undefined,true,"recover");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-context-meter");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.context.read"&&row.input.id==="conversation"));
  await app.type("id:assistant-input","/compact");await app.submit("id:assistant-input");
  await app.waitFor("label:Check status");
  expect(app.value("id:assistant-input")).toBe("/compact");
  exposeCompaction();
  await app.press("label:Check status");
  await app.waitUntil(()=>app.value("id:assistant-input")==="");
  expect(calls.filter(row=>row.name==="platform.agent.context.compact").length).toBe(1);
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
 }finally{app.dispose();}
});

test("上下文详情按钮重试复用同一申请标识和同一修订",async()=>{
 const {app,calls}=await fixture(false,undefined,true,"retry");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("id:assistant-context-meter");
  await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.context.read"&&row.input.id==="conversation"));
  await app.press("id:assistant-context-meter");
  await app.press("label:Compact context now");
  await app.waitFor("label:Retry compaction");
  await app.press("label:Retry compaction");
  const compact=calls.filter(row=>row.name==="platform.agent.context.compact");
  expect(compact.length).toBe(2);
  expect(compact[0].input).toEqual(compact[1].input);
  expect(calls.slice(calls.indexOf(compact[0])+1,calls.indexOf(compact[1])).some(row=>row.name==="platform.agent.sessions.read"&&row.input.id==="conversation")).toBe(true);
 }finally{app.dispose();}
});

test("回复动作是图标入口，版本读回后呈现对应模型名且不写入",async()=>{
 const {app,calls}=await fixture(false,undefined,true,"success");
 try{
  await app.press("label:AI assistant");
  await app.waitFor("label:Previous reply version");
  expect(app.shows("label:Synthetic model")).toBe(true);
  expect(app.shows("label:Copy reply")).toBe(true);
  await app.press("label:Previous reply version");await app.waitFor("text:Synthetic original reply");
  expect(app.shows("label:Synthetic old model")).toBe(true);
  await app.press("label:Next reply version");await app.waitFor("text:Synthetic newer reply");
  expect(calls.filter(row=>row.name==="platform.agent.sessions.reply-version").map(row=>row.input.version)).toEqual([1]);
  expect(calls.filter(row=>row.name==="platform.agent.run.start").length).toBe(0);
 }finally{app.dispose();}
});

test("受管 UI 夹具的工作中或未知回执只核对原计划，不重发动作或生成",async()=>{
 for(const status of ["working","unknown"] as const){
  const {app,calls}=await fixture(false,undefined,true,undefined,false,()=>1,false,false,false,status);
  try{
   await app.press("label:AI assistant");await app.waitFor("label:Check status");
   await app.waitUntil(()=>calls.some(row=>row.name==="platform.agent.confirmations.list"&&Array.isArray(row.input.runIds)&&row.input.runIds.includes("synthetic-approval-run")));
   expect(calls.filter(row=>row.name==="platform.agent.confirmations.list"&&row.input.runIds).length).toBe(1);
   expect(app.shows("label:Confirm tasks")).toBe(false);
   expect(app.shows("label:Regenerate")).toBe(false);
   await app.press("label:Check status");
   expect(calls.filter(row=>row.name==="platform.agent.confirmations.check").map(row=>row.input)).toEqual([{confirmationId:"synthetic-plan"}]);
   expect(calls.some(row=>row.name==="platform.agent.confirmations.decide"||row.name==="platform.agent.run.start")).toBe(false);
  }finally{app.dispose();}
 }
});
