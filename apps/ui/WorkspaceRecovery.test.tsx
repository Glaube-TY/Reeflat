import {test,expect,open} from "nsh/test";
import {createWorkspaceRecovery} from "./WorkspaceRecovery";
import {serialize,verifyBaseline,workbenchReceiver,acceptSyncNotice,syncAttention,syncNotice,syncNoticeAction,type Workbench,type SyncNotice} from "./workbench";
import {actionFailureText} from "./feedback-copy";
import {settingsReads} from "./account-state";

const original="01000000-0000-7000-8000-000000000001";
const workspaceId="01000000-0000-7000-8000-000000000002";
const workbench:Workbench={context:"fixture-context",state:"shared-state",selectionState:"selection",activeWorkspaceId:workspaceId,
 preferences:{id:null,revision:0,globalThemeKey:"",workspaceSidebarVisible:true,panelHeadersVisible:true},
 workspaces:[{id:workspaceId,name:"Saved"}],panels:[]};

test("重开保留原意图，未决时阻止同范围，也不改写其他范围",async()=>{
 const calls:{operation:string;input:object}[]=[];
 let outcome:"unknown"|"rejected"="unknown",retained=true;
 const result=()=>({requestId:original,operation:"workspace",createdAt:1,outcome,input:{workspaceId,name:"Retained"}});
 const bus=async<T,>(operation:string,input:object={})=>{
  calls.push({operation,input});
  if(operation==="platform.workspaces.pending")return (retained?[result()]:[]) as T;
  if(operation==="platform.workspaces.outcome")return result() as T;
  if(operation==="platform.workspaces.forget"){retained=false;return null as T;}
  throw Error("unexpected_operation");
 };
 const recovery=createWorkspaceRecovery(bus,async()=>workbench);
 await recovery.refresh(workbench);
 expect(recovery.entries(workbench)[0].input.name).toBe("Retained");
 expect(recovery.blocked(workbench,"change",{workspaceId})).toBe(true);
 expect(recovery.blocked(workbench,"change",{workspaceId:""})).toBe(true);
 expect(recovery.blocked(workbench,"change",{workspaceId:"other"})).toBe(false);
 expect(recovery.blocked(workbench,"preferences",{})).toBe(false);
 const rejected=async(action:()=>Promise<unknown>)=>{try{await action();return false;}catch{return true;}};
 expect(await rejected(()=>recovery.before(workbench,"change",{workspaceId}))).toBe(true);
 expect(await rejected(()=>recovery.before(workbench,"change",{action:"reorder",workspaceId,leftId:"other",rightId:""}))).toBe(true);
 expect(await rejected(()=>recovery.before(workbench,"change",{workspaceId:"other"}))).toBe(false);
 expect(await rejected(()=>recovery.before(workbench,"preferences",{}))).toBe(false);
 expect(await rejected(()=>recovery.adopt(workbench,recovery.entries(workbench)[0]))).toBe(true);
 expect(calls.some(call=>call.operation==="platform.workspaces.forget")).toBe(false);
 outcome="rejected";
 await recovery.refresh(workbench);
 const saved=await recovery.adopt(workbench,recovery.entries(workbench)[0]);
 expect(saved.workspaces[0].name).toBe("Saved");
 expect(recovery.entries(workbench)).toHaveLength(0);
 expect(calls.filter(call=>call.operation==="platform.workspaces.forget").map(call=>call.input)).toEqual([{context:workbench.context,requestId:original}]);
 expect(calls.every(call=>call.operation!=="platform.workspaces.change")).toBe(true);
});

test("重新核对已成功的原请求后显式采纳，不发送原写入",async()=>{
 const calls:string[]=[];
 const saved={...workbench,workspaces:[{id:workspaceId,name:"Confirmed"}]};
 const retained={requestId:original,operation:"workspace",createdAt:1,outcome:"confirmed",input:{workspaceId,name:"Confirmed"}};
 const request=async<T,>(operation:string)=>{
  calls.push(operation);
  if(operation==="platform.workspaces.pending")return [retained] as T;
  if(operation==="platform.workspaces.outcome")return retained as T;
  if(operation==="platform.workspaces.forget")return null as T;
  throw Error("unexpected_operation");
 };
 const recovery=createWorkspaceRecovery(request,async()=>saved);
 await recovery.refresh(workbench);
 expect(calls).toEqual(["platform.workspaces.pending","platform.workspaces.outcome"]);
 expect((await recovery.adopt(workbench,recovery.entries(workbench)[0])).workspaces[0].name).toBe("Confirmed");
 expect(calls).toEqual(["platform.workspaces.pending","platform.workspaces.outcome","platform.workspaces.outcome","platform.workspaces.forget"]);
});

test("旧响应与异上下文无效，仅令牌变化保留挂载对象",()=>{
 const visible={...workbench},receiver=workbenchReceiver(visible);
 const old=receiver.begin(),latest=receiver.begin();
 expect(receiver.accept({...visible,state:"updated",selectionState:"second"},latest)).toBe(true);
 expect(receiver.current()===visible).toBe(true);
 expect(receiver.accept(workbench,old)).toBe(false);
 expect(receiver.accept({...workbench,context:"other"},receiver.begin())).toBe(false);
 expect(visible.state).toBe("updated");
 expect(visible.selectionState).toBe("second");
 const renamed=JSON.parse(JSON.stringify(visible));
 renamed.workspaces[0].name="Reading";
 expect(receiver.accept(renamed,receiver.begin(),true)).toBe(true);
 expect(receiver.current().panels===visible.panels).toBe(true);
 expect(receiver.current().preferences===visible.preferences).toBe(true);
 expect(receiver.current().workspaces[0].name).toBe("Reading");
});

test("写前重读允许等值推进，拒绝目标、成员、权限和信封变化",()=>{
 const rename={workspaceId,action:"rename",name:"Draft"};
 const accepts=(latest:Workbench,payload:object=rename)=>{
  try{verifyBaseline(workbench,latest,"change",payload);return true;}catch{return false;}
 };
 expect(accepts({...workbench,state:"next"})).toBe(true);
 for(const field of ["state","context","requestId"])expect(accepts(workbench,{...rename,[field]:"override"})).toBe(false);
 for(const patch of [{context:"other"},{workspaces:[]},{workspaces:[{id:workspaceId,name:"Saved",conflicted:true}]},{workspaces:[{id:workspaceId,name:"Remote"}]}])expect(accepts({...workbench,...patch})).toBe(false);
 expect(accepts(workbench,{action:"createPanel",workspaceId,panelId:"new",moduleKey:"disabled",viewKey:"main"})).toBe(false);
 for(const locale of ["en","zh"] as const)expect(actionFailureText(locale,"private/path?secret=abc")).toBe(actionFailureText(locale,"operation_failed"));
});

test("同步通知合并重复修订，忽略旧状态，保留正在编辑的输入",()=>{
 const local:SyncNotice={local:"bucket",role:"bucket",kind:"s3",attention:false,active:true,paused:false,
  revoked:false,changed:false,blocked:false,weak:false,unlock:false,moved:false,pending:false,canCancel:false};
 const paused={...local,paused:true,active:false,unlock:true,attention:true};
 const context="settings";
 acceptSyncNotice(context,"2",paused);
 expect(syncAttention(context)).toBe(true);
 expect(syncNotice("elsewhere")).toBe(undefined);
 for(const revision of ["2","1","0","invalid"])acceptSyncNotice(context,revision,local);
 const current=syncNotice(context);
 expect(current).toBe(paused);
 expect(syncNoticeAction(current,current,false,false)).toBe("wait");
 expect(syncNoticeAction(current,local,true,false)).toBe("wait");
 expect(syncNoticeAction(current,local,false,true)).toBe("preserve");
 expect(syncNoticeAction(current,local,false,false)).toBe("apply");
 acceptSyncNotice(context,"3",local);
 expect(syncAttention(context)).toBe(false);
});

test("常驻设置按最近一次完整读取发布，跳过迟到的候选中枢和错误",async()=>{
 let visible=true,owner="a",notice:SyncNotice|undefined;
 const reads=settingsReads(()=>visible,()=>owner,()=>notice);
 const shown:string[]=[];
 let release!:()=>void;
 const slow=new Promise<void>(resolve=>{release=resolve;});
 async function list(name:string,targets:Promise<void>){
  const ticket=reads.begin();
  if(!ticket)return;
  try{
   const devices=await Promise.resolve(name);
   if(!ticket.current())return;
   await targets;
   if(ticket.current())shown.push(devices);
  }catch{if(ticket.current())shown.push("error");}
  finally{ticket.finish();}
 }
 const stale=list("pending",slow);
 await Promise.resolve();
 await list("active",Promise.resolve());
 release();await stale;
 expect(shown).toEqual(["active"]);
 const old=reads.begin()!;
 notice={local:"bucket",role:"bucket",kind:"s3",attention:true,active:false,paused:true,
  revoked:false,changed:false,blocked:false,weak:false,unlock:true,moved:false,pending:false,canCancel:false};
 expect(old.current()).toBe(false);
 reads.invalidate();
 visible=false;expect(reads.begin()).toBe(undefined);
 reads.invalidate();reads.invalidate();
 visible=true;expect(reads.ready()).toBe(true);
 const ticket=reads.begin()!;
 expect(reads.ready()).toBe(false);
 owner="b";expect(ticket.current()).toBe(false);
 const same=reads.begin()!;visible=false;expect(same.current()).toBe(false);
});

test("工作区重排保留手势锚点，拒绝已删除的目标",()=>{
 const before={...workbench,listGeneration:"before"};
 const latest={...workbench,listGeneration:"after"};
 const payload={action:"reorder",workspaceId,listGeneration:"before",leftId:"",rightId:""};
 verifyBaseline(before,latest,"change",payload);
 let rejected=false;
 try{verifyBaseline(before,{...latest,workspaces:[]},"change",payload);}catch{rejected=true;}
 expect(rejected).toBe(true);
});

test("同一上下文串行，拒绝不阻塞后续命令，回包不明只能核对",async()=>{
 const order:number[]=[];
 const first=serialize("ctx",async()=>{order.push(1);await Promise.resolve();order.push(2);throw Error("conflict");});
 const second=serialize("ctx",async()=>{order.push(3);});
 await Promise.all([first.catch(()=>{}),second]);
 expect(order).toEqual([1,2,3]);
 const recovery=createWorkspaceRecovery(async<T,>(operation:string)=>(operation.endsWith(".pending")?[]:null) as T);
 await recovery.refresh(workbench);
 recovery.protect(workbench,"change",original,{workspaceId,name:"Raw"});
 await recovery.refresh(workbench);
 expect(recovery.blocked(workbench,"change",{workspaceId})).toBe(true);
 expect(recovery.entries(workbench)[0].outcome).toBe("unknown");
 expect(await recovery.adopt(workbench,recovery.entries(workbench)[0]).then(()=>false,()=>true)).toBe(true);
});

test("空列表、一条和一百二十八条长文本恢复项下壳体、设置、导航偏移为零",async()=>{
 for(const platform of ["windows","web","android"] as const){
  const mobile=platform==="android",desktop=platform==="windows";
  const bounds:string[]=[];
  for(const count of [0,1,128]){
   const pending=Array.from({length:count},(_,index)=>({requestId:"01000000-0000-7000-8000-"+String(index).padStart(12,"0"),createdAt:index,operation:"workspace",outcome:"rejected"}));
   const writes:string[]=[];
   const app=await open("./App.tsx",{width:mobile?400:1000,height:800,platform,colorScheme:count===128?"dark":"light",host:{handlers:{
    ready:()=>JSON.stringify({mobile,android:mobile,desktop,browser:platform==="web",spaceName:"Example",language:"zh",mode:count===128?"dark":"light"}),
    "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
    command:(packet:unknown)=>{
     const {id,operationId,input}=JSON.parse(String(packet));
     const title={zh:"笔记",en:"Notes"};
     const results:Record<string,unknown>={
      "system.status":{},"platform.workspaces.read":workbench,
      "platform.workspaces.pending":pending,
      "platform.workspaces.outcome":{...pending.find(row=>row.requestId===input?.requestId),error:"conflict",input:{action:"create",workspaceId:original,name:"中文 Draft ".repeat(80)}},
      "platform.ui.sidebars.read":{widths:{}},
      "platform.settings.shared.read":{state:"saved",value:{schema:1,icons:[],cards:[],tabs:["notes/main"]}},
      "platform.plugins.list":{items:[{key:"notes",name:title,installed:true,enabled:true,registered:true,trustedBuiltin:true,bundled:true,views:[{key:"main",title,role:"primary",hosts:["mobilePage"]}]}]}
     };
     if(operationId.endsWith(".forget")||operationId==="platform.workspaces.change")writes.push(operationId);
     return JSON.stringify({ok:true,id,result:results[operationId]??{items:[],unreadCount:0}});
    }
   }}});
   try{
    const targets=mobile?["label:设置","id:mobile-tabs"]:["id:workspace-frame","id:设置","text:Saved",...(desktop?["text:Example"]:[])];
    const measure=(selector:string)=>{
     const {x,y,width,height}=app.layout(selector)!;
     return [x,y,width,height];
    };
    for(const target of targets)await app.waitFor(target);
    if(count){
     await app.waitFor("id:feedback-action");
     const button=app.layout("id:feedback-action")!;
     expect(button.height>=44&&button.y+button.height<=(mobile?744:784)).toBe(true);
     if(!mobile)expect(button.x>500&&button.y>400).toBe(true);
    }
    const shell=targets.map(measure);
    if(count){
     await app.press("id:feedback-action");
     await app.waitFor("id:workspace-review");
     expect(targets.map(measure)).toEqual(shell);
     await app.keyboard.press("escape");
     await app.waitUntil(()=>!app.shows("id:workspace-review"));
    }
    await app.press(targets[mobile?0:1]);
    if(mobile){await app.waitFor("text:通用");await app.press("text:通用");}
    await app.waitFor("id:review-changes");
    bounds.push(JSON.stringify([shell,measure("id:review-changes")]));
    expect(writes).toHaveLength(0);
   }finally{app.dispose();}
  }
  expect(new Set(bounds).size).toBe(1);
 }
});

test("窗口失焦和连续提交只创建一次，选择失败时保留已创建工作区",async()=>{
 let allocated=0,created=false,selections=0;
 const changes:{name:string;state:string;workspaceId:string;requestId:string}[]=[];
 const app=await open("./App.tsx",{width:1000,height:720,platform:"windows",host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,language:"zh",spaceName:"Example"}),
  "window.control":()=>JSON.stringify({focused:true,maximized:false,fullscreen:false}),
  command:(packet:unknown)=>{
   const {operationId,id,input}=JSON.parse(String(packet));
   let result:unknown={items:[],unreadCount:0};
   if(operationId==="platform.ui.sidebars.read")result={widths:{}};
   if(operationId==="platform.workspaces.pending")result=[];
   if(operationId==="identity.allocate")result="01000000-0000-7000-8000-"+String(100+ ++allocated).padStart(12,"0");
   if(operationId==="platform.workspaces.read")result={...workbench,state:created?"saved":allocated?"advanced":"original",workspaces:created?[...workbench.workspaces,{id:changes[0].workspaceId,name:"阅读"}]:workbench.workspaces};
   if(operationId==="platform.workspaces.change"){created=true;changes.push(input);}
   if(operationId==="platform.workspaces.select"){selections++;return JSON.stringify({ok:false,id,code:"conflict"});}
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 try{
  await app.waitFor("id:新建工作区");await app.press("id:新建工作区");
  await app.waitFor("label:工作区名称");await app.type("label:工作区名称","阅读");
  await app.keyboard.press("enter");await app.keyboard.press("enter");
  await app.waitFor("text:工作区已创建。请从侧栏切换。");
  expect(app.shows("text:阅读")).toBe(true);
  expect(changes).toHaveLength(1);
  expect(changes[0].state).toBe("advanced");
  expect(changes[0].requestId===changes[0].workspaceId).toBe(false);
  expect(selections).toBe(1);
 }finally{app.dispose();}
});
