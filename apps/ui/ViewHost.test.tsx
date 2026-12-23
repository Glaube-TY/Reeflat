import {createLayerRegistry} from "./layers";
import {expect,open,test} from "nsh/test";
import {connectView,pollViews,registerViewSession,sameSurface,navigationReceipt,type Surface} from "./view-host";
import {hasView} from "./PluginView";
import {summaryList} from "./shared-controls";
import {light,dark} from "./kestrel";
import {storeLauncherIcon} from "./view-resources";
import {DialogSession} from "./dialog-session";

const mounted:Surface={moduleKey:"tasks",viewKey:"main",mount:"mobilePrimary",surfaceId:"a",sessionId:"s",generation:1,contentRevision:1,readOnly:false,trustedBuiltin:true};

test("启动器按内容摘要复用，同步校验版本，删除后重写",async()=>{
 const calls:string[]=[];
 let deleted=false;
 const session={operation:async<T,>(name:string)=>{calls.push(name);return {contentHash:"abc",revision:3,deleted} as T;}};
 const png={pngBase64:"abc",contentHash:"abc"};
 expect(await storeLauncherIcon(session,"id",png,3)).toBe("reused");
 expect(await storeLauncherIcon(session,"id",png,2).then(()=>false,()=>true)).toBe(true);
 deleted=true;
 expect(await storeLauncherIcon(session,"id",png,3)).toBe("saved");
 expect(calls).toEqual(["icon-file","icon-file","icon-file","set-icon"]);
});

test("启动器外链拒绝失效租约、只读、越权与不安全协议",async()=>{
 for(const fault of ["generation","readOnly","untrusted","close","javascript:alert(1)","file://host/a","data:,x","https://?broken","https://bad host"]){
  const source={...mounted,moduleKey:"launcher"};
  let invoked=0,checked=0;
  const session=connectView(source,"zh",0,async()=>source,()=>{},async<T,>(op:string)=>{
   if(op.endsWith("invoke")){
    invoked++;
    if(fault==="close")session.close();
    return {state:"client-required",uri:fault.includes(":")?fault:"https://example.org/"} as T;
   }
   checked++;
   return {...source,generation:fault==="generation"?2:1,readOnly:fault==="readOnly",trustedBuiltin:fault!=="untrusted"} as T;
  });
  const refused=await session.operation("launch",{id:"a"}).then(()=>false,()=>true);
  expect(refused).toBe(true);
  expect(invoked).toBe(1);
  if(fault==="generation")expect(checked>0).toBe(true);
  session.close();
 }
});

test("原生注册表拒绝缺失视图，导航回执区分面板与代次",()=>{
 expect(hasView({moduleKey:"welcome",viewKey:"main"})).toBe(true);
 for(const route of ["notes/main","notes/recent","notes/topic","notes/favorites","tasks/main","tasks/today"]){
  const [moduleKey,viewKey]=route.split("/");
  expect(hasView({moduleKey,viewKey})).toBe(true);
 }
 expect(hasView({moduleKey:"tasks",viewKey:"unknown"})).toBe(false);
 expect(sameSurface(mounted,{...mounted,generation:2})).toBe(false);
 expect(navigationReceipt(mounted)).toEqual({targetSurfaceId:"a",targetGeneration:1});
 expect(navigationReceipt({...mounted,mount:"desktop",panelId:"p"})).toEqual({panelId:"p"});
});

test("跨视图详情只提交一次，未保存内容可以阻止离开",async()=>{
 const calls:string[]=[];
 const target={moduleKey:"notes",viewKey:"main",detail:{operationKey:"open-note",entityId:"note"}};
 const session=connectView({...mounted},"zh",0,async route=>{calls.push(route.moduleKey);return {...mounted,surfaceId:"b"};},()=>{},async<T,>(key:string,input?:object)=>{
  calls.push(key);
  if(key.endsWith("complete"))expect(input).toEqual({surfaceId:"a",requestId:"nav",targetSurfaceId:"b",targetGeneration:1});
  return {...mounted,navigation:{...target,id:"nav"}} as T;
 });
 session.bind(async()=>{},async()=>false);
 expect(await session.leave()).toBe(false);
 await session.refresh();
 expect(calls).toEqual(["platform.views.describe","platform.views.navigation.claim","notes","platform.views.navigation.complete"]);
 session.close();
 let failed=false;
 try{await session.deliver(target);}catch{failed=true;}
 expect(failed).toBe(true);
});

test("摘要按服务排序并去重，过期翻页不得串入其他选项",async()=>{
 const list=summaryList(()=>{});
 const one={id:"1",title:"甲"},two={id:"2",title:"乙"};
 let resume!:()=>void;
 await list.refresh("updated",true,async()=>({items:[two,one,one],next:async()=>{await new Promise<void>(resolve=>resume=resolve);return {items:[two]};}}));
 expect(list.state().rows).toEqual([two,one]);
 const old=list.more();
 await list.refresh("created",true,async()=>({items:[one]}));
 resume();await old;
 expect(list.state().rows).toEqual([one]);
 list.dispose();
});

test("受保护表单按修订拼接跨块中文草稿",async()=>{
 const bytes=new TextEncoder().encode(JSON.stringify({title:"文档"}));
 const session=await DialogSession.open(async(action,input)=>{
  expect(action).toBe("read");
  if(!input?.part)return {ok:true,result:{revision:4,textBytes:0,valuesBytes:bytes.length}};
  expect(input.revision).toBe(4);
  const offset=Number(input.offset);
  const contentBase64=btoa(String.fromCharCode(...bytes.slice(offset,offset+2)));
  return {ok:true,result:{offset,totalBytes:bytes.length,contentBase64}};
 });
 expect(session.saved.values).toEqual({title:"文档"});
});

test("浅深色普通、密码和搜索输入框占位字对比度至少 4.5",()=>{
 function luminance(color:string){
  const [r,g,b]=[1,3,5].map(i=>parseInt(color.slice(i,i+2),16)/255).map(v=>v<=0.04045?v/12.92:((v+0.055)/1.055)**2.4);
  return .2126*r+.7152*g+.0722*b;
 }
 for(const theme of [light,dark]){
  const ink=luminance(theme["text-secondary"]);
  for(const color of [theme["input-bg"],theme["surface-soft"],theme.surface]){
   const fill=luminance(color);
   expect((Math.max(fill,ink)+.05)/(Math.min(fill,ink)+.05)>=4.5).toBe(true);
  }
 }
});

test("视图调用按序限四，控制命令直达，旧租约不发，失败不重试",async()=>{
 const sent:string[]=[],release:(()=>void)[]=[];
 let reads=0;
 const session=(mount:Surface["mount"])=>connectView({...mounted,mount},"zh",0,async()=>mounted,()=>{},async<T,>(key:string,input?:object)=>{
  if(key.endsWith("describe")){reads++;return {...mounted,mount} as T;}
  const op=(input as {operationId:string}).operationId;
  sent.push(op);
  await new Promise<void>(done=>release.push(done));
  if(op==="tasks/3")throw Error("failed");
  return true as T;
 });
 const main=session("desktop"),card=session("mobileBento"),stale=session("mobilePrimary");
 const pending=[main,card,main,main,stale,card,main].map((entry,index)=>entry.operation(String(index),{},true).catch(error=>error.message));
 stale.close();
 await main.refresh();
 expect(reads).toBe(1);
 expect(sent).toEqual(["tasks/0","tasks/1","tasks/2","tasks/3"]);
 release.splice(0).forEach(done=>done());
 await new Promise(resolve=>setTimeout(resolve,20));
 expect(sent.slice(4)).toEqual(["tasks/5","tasks/6"]);
 release.splice(0).forEach(done=>done());
 expect(await Promise.all(pending)).toEqual([true,true,true,"failed","view_unavailable",true,true]);
 main.close();card.close();
});

test("串行宿主先完成表单导航，退栈后再发布内容修订",async()=>{
 const events:string[]=[];
 let waiting=true,claimed=false,notify!:()=>void;
 const refreshed=new Promise<void>(resolve=>notify=resolve);
 let progress:{submitting:()=>void;closed:(ok:boolean)=>void}|undefined;
 const session=connectView({...mounted},"zh",0,async()=>({...mounted,surfaceId:"target"}),state=>{
  if(state.contentRevision!==mounted.contentRevision){events.push("reload");notify();}
 },async<T,>(key:string)=>{
  if(key.endsWith("claim")){claimed=true;events.push("claim");}
  if(key.endsWith("complete"))events.push("complete");
  return {...mounted,contentRevision:2,dialogRequestId:waiting?"request":undefined,
   navigation:waiting&&!claimed?{moduleKey:"notes",viewKey:"main",id:"target"}:undefined} as T;
 },(_view,_locale,_focus,_bar,step)=>{progress=step;});
 await session.refresh();
 expect(events).toEqual([]);
 progress!.submitting();
 await new Promise(resolve=>setTimeout(resolve,15));
 expect(events).toEqual(["claim","complete"]);
 waiting=false;
 progress!.closed(true);
 await refreshed;
 expect(events).toEqual(["claim","complete","reload"]);
 session.close();
});

test("选择列表的手势与返回先交给子层，外部点击不取消原表单",async()=>{
 const stack=createLayerRegistry();
 stack.open({key:"form",kind:"modal"});
 stack.childPopup(true);
 expect(stack.press(1,{x:10,y:10},false)).toBe(false);
 expect(stack.escapeKey(false,false)).toBe(true);
 stack.childPopup(false);
 expect(stack.release(1,{x:10,y:10},false)).toBe(false);
 expect(stack.top()?.key).toBe("form");
 expect(await stack.dismiss("escape")).toBe(true);
});

test("仅同一租约队首提交后交付，确认前不切路由，失败和旧回包不能切换",async()=>{
 for(const denied of [false,true]){
  const events:string[]=[];
  let step:{prepareClose:(save:()=>Promise<boolean>)=>void;submitting:()=>void;closed:(ok:boolean)=>void}|undefined;
  const surface={...mounted,dialogRequestId:"form",navigation:{id:"nav",moduleKey:"notes",viewKey:"main"}};
  const session=connectView({...mounted},"zh",0,async(_target,handoff)=>{
   events.push("deliver");handoff!.stage(()=>events.push("show"));return {...mounted,surfaceId:"b"};
  },()=>{},async<T,>(key:string)=>{
   if(key.endsWith("claim"))events.push("claim");
   if(key.endsWith("complete"))events.push("complete");
   return surface as T;
  },(_view,_locale,_focus,_bar,progress)=>{if(progress?.prepareClose)step={...progress,prepareClose:progress.prepareClose};});
  session.bind(async()=>{},async()=>true);
  await session.refresh();
  expect(events).toEqual([]);
  expect(await session.leave()).toBe(false);
  expect(await session.prepareWindowClose()).toBe(false);
  step!.prepareClose(async()=>!denied);
  expect(await session.prepareWindowClose()).toBe(!denied);
  expect(await session.leave()).toBe(false);
  step!.submitting();
  expect(await session.prepareWindowClose()).toBe(false);
  await new Promise(resolve=>setTimeout(resolve,15));
  await session.refresh();
  expect(events).toEqual(["claim","deliver","complete"]);
  step!.closed(!denied);
  step!.closed(true);
  expect(events.join("/")).toBe(denied?"claim/deliver/complete":"claim/deliver/complete/show");
  session.close();
 }
});

test("追加面板和移动路由保留来源租约与活动表单",async()=>{
 for(const mode of ["desktop","mobile"]){
  const app=await open("./ViewLeaseWitness.tsx",{width:420,height:480,platform:"windows"});
  try{
   await app.press("id:"+mode);
   await app.type("id:title","未提交");
   await app.waitFor("text:draft=未提交");
   await app.press("id:"+mode);
   await app.waitFor("text:view1#2");
   for(const expected of ["closed=0","view0#1","draft=未提交"])expect(app.texts().includes(expected)).toBe(true);
  }finally{app.dispose();}
 }
});

test("后台轮询七个面板只运行一轮，主动读取直达",async()=>{
 const calls:string[]=[];
 let unlock!:()=>void;
 const block=new Promise<void>(resolve=>unlock=resolve);
 const sessions=Array.from({length:7},(_,index)=>{
  const surface={...mounted,surfaceId:"panel"+index,mount:"desktop" as const};
  return registerViewSession(surface,"zh",34,async()=>surface,()=>{},async<T,>()=>{
   calls.push(surface.surfaceId);
   if(calls.length===8)await block;
   return surface as T;
  });
 });
 try{
  await new Promise(resolve=>setTimeout(resolve,15));
  const first=pollViews();
  await pollViews();
  await sessions[6].refresh();
  expect(calls.slice(7)).toEqual(["panel0","panel6"]);
  unlock();
  await first;
  expect(calls.slice(9)).toEqual(["panel1","panel2","panel3","panel4","panel5","panel6"]);
 }finally{unlock();for(const session of sessions)session.close();}
});
test("仅轮询读取的宿主 Busy 可等下次读取，拒绝重放写",async()=>{
 const calls:string[]=[];
 const binding=new DialogSession(async action=>{
  calls.push(action);
  if(calls.length===2)return {ok:true,result:{phase:"waiting"}};
  if(calls.length===3)return {ok:false,code:"Busy"};
  throw Error("Busy");
 },{revision:1} as import("./dialog-session").Metadata,{text:"",values:{}});
 expect(await binding.status()).toBe(undefined);
 expect((await binding.status())?.phase).toBe("waiting");
 for(const action of [()=>binding.status(),()=>binding.submit(true),()=>binding.ack()]){
  let failed=false;
  try{await action();}catch{failed=true;}
  expect(failed).toBe(true);
 }
 expect(calls).toEqual(["read","read","read","submit","ack"]);
});

test("胶囊打开笔记先交付导航，来源列表在操作返回后补刷",async()=>{
 const events:string[]=[];
 let finish!:()=>void,done!:()=>void,waiting=false;
 const receipt=new Promise<void>(resolve=>finish=resolve);
 const refreshed=new Promise<void>(resolve=>done=resolve);
 const origin={...mounted,moduleKey:"capsules"};
 const session=connectView(origin,"zh",0,async target=>{
  events.push(target.moduleKey);
  return {...mounted,moduleKey:"notes",surfaceId:"target"};
 },state=>{
  if(state.contentRevision===2){events.push("reload");done();}
 },async<T,>(key:string)=>{
  if(key.endsWith("invoke")){waiting=true;await receipt;}
  if(key.endsWith("claim"))events.push("claim");
  if(key.endsWith("complete")){events.push("complete");waiting=false;finish();}
  return {...origin,contentRevision:2,navigation:waiting?{id:"nav",moduleKey:"notes",viewKey:"main",detail:{operationKey:"open-source-note",entityId:"note"}}:undefined} as T;
 });
 const operation=session.operation("open-note",{capsuleId:"source"});
 await session.refresh();
 await operation;
 await refreshed;
 expect(events).toEqual(["claim","notes","complete","reload"]);
 session.close();
});
