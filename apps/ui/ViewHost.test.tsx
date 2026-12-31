import {expect,open,test} from "nsh/test";
import {admitNavigation,navigationQueue,sessionProjection,clearProjections} from "./workbench";
import {pendingChanges,controlMonitor,surfaceIds,checkControls,summaryPage,invalidatePages,pageKey,pageValue,editorProtection,deliverTo,connectView,pollViews,registerViewSession,sameSurface,navigationReceipt,type Surface} from "./view-host";
import {hasView} from "./PluginView";
import {summaryList} from "./shared-controls";
import {light,dark} from "./kestrel";
import {storeLauncherIcon} from "./view-resources";
import {DialogSession} from "./dialog-session";

const mounted:Surface={moduleKey:"tasks",viewKey:"main",mount:"mobilePrimary",surfaceId:"a",sessionId:"s",generation:1,contentRevision:1,readOnly:false,trustedBuiltin:true};

test("工作区几何按身份同步命中，清理后拒绝迟到的回填",()=>{
 const slot=sessionProjection<number>("layout","workspace/panel");
 slot.save(12);
 expect(sessionProjection<number>("layout","workspace/panel").peek()).toBe(12);
 expect(sessionProjection<number>("layout","other/panel").peek()).toBe(undefined);
 clearProjections();slot.save(15);
 expect(sessionProjection<number>("layout","workspace/panel").peek()).toBe(undefined);
});

test("同步离开需要所有保护器明确放行，异步保护不得跳过",async()=>{
 const source={...mounted,viewScope:"local"};
 const panel=connectView(source,"zh",0,async()=>source,()=>{});
 expect(panel.canSwitch()).toBe(true);
 let permitted=false;
 panel.bind(async()=>{},async()=>permitted);
 expect(panel.canSwitch()).toBe(false);
 panel.bind(async()=>{},async()=>permitted,undefined,()=>permitted);
 permitted=true;
 const remove=panel.protect(async()=>false);
 expect(panel.canSwitch()).toBe(false);
 expect(await panel.leave()).toBe(false);
 remove();expect(panel.canSwitch()).toBe(true);
 panel.composition(true);expect(panel.canSwitch()).toBe(false);
 panel.close();expect(panel.canSwitch()).toBe(false);
});

test("首屏同步读取隔离查询和内容代次，旧回包无法复活",()=>{
 const source={...mounted,viewScope:"one",accessGeneration:1};
 const panel=connectView(source,"zh",0,async()=>source,()=>{});
 const query=panel.projection<{items:string[]}>("list","week");
 query.save({items:["one"]});
 expect(query.peek()?.items).toEqual(["one"]);
 expect(panel.projection("list","month").peek()).toBe(undefined);
 invalidatePages("tasks");query.save({items:["obsolete"]});
 expect(panel.projection("list","week").peek()).toBe(undefined);
 panel.close();
});

test("最后一次纯选择生效，返回原目标保留，深链各执行一次",async()=>{
 const queue=navigationQueue(),calls:string[]=[];
 let resume!:()=>void;
 const start=new Promise<void>(resolve=>resume=resolve);
 const first=queue.schedule(true,async current=>{await start;if(current())calls.push("B");});
 const visit=(name:string,pure=true)=>queue.schedule(pure,async current=>{if(current())calls.push(name);});
 const pending=[first,visit("C"),visit("A")];
 resume();await Promise.all(pending);
 expect(calls).toEqual(["A"]);
 await Promise.all([visit("write",false),visit("confirm",false),visit("D"),visit("E")]);
 expect(calls).toEqual(["A","write","confirm","E"]);
});

test("只重投未入队的导航请求，不重放业务写入和未知结果",async()=>{
 let attempts=0;
 const select=()=>++attempts===1?Promise.reject(Error("Busy")):Promise.resolve("ready");
 expect(await admitNavigation("platform.workspaces.select",select)).toBe("ready");
 expect(attempts).toBe(2);
 for(const [operation,reason] of [["platform.views.invoke","Busy"],["platform.workspaces.select","unknown"],["platform.views.open","unknown"],["platform.workspaces.layout.read","Busy"]]){
  attempts=0;
  await admitNavigation(operation,()=>{attempts++;return Promise.reject(reason);}).catch(error=>expect(error).toBe(reason));
  expect(attempts).toBe(operation==="platform.workspaces.layout.read"?4:1);
 }
});

test("流式开关只在宿主明确拒绝入队时等待，沿用原请求且有上限",async()=>{
 for(const operation of ["platform.views.open","platform.views.close"]){
  let attempts=0;
  const submit=()=>++attempts<5?Promise.reject(Error("Busy")):Promise.resolve("accepted");
  expect(await admitNavigation(operation,submit)).toBe("accepted");
  expect(attempts).toBe(5);
 }
 let exhausted=0;
 await admitNavigation("platform.views.open",()=>{exhausted++;return Promise.reject("Busy");}).catch(reason=>expect(reason).toBe("Busy"));
 expect(exhausted).toBe(9);
});

test("热目标同栈显示，异步确认只提交最新选择，副作用是屏障",async()=>{
 const queue=navigationQueue(),shown:string[]=[],confirmed:string[]=[];
 let release!:()=>void;
 const gate=new Promise<void>(resolve=>release=resolve);
 const select=(id:string)=>queue.schedule(true,async current=>{await gate;if(current())confirmed.push(id);},()=>shown.push(id));
 const pending=[select("B"),select("C"),select("A")];
 expect(shown).toEqual(["B","C","A"]);
 release();await Promise.all(pending);
 expect(confirmed).toEqual(["A"]);
 const write=queue.schedule(false,async()=>{await gate;confirmed.push("write");});
 const final=select("D");
 expect(shown).toEqual(["B","C","A"]);
 await Promise.all([write,final]);expect(confirmed).toEqual(["A","write","D"]);
});

test("新选择不等待旧回执，确认任务仍按序执行",async()=>{
 const queue=navigationQueue(),visible:string[]=[];
 let release!:()=>void;
 const slow=new Promise<void>(resolve=>release=resolve);
 const stale=queue.schedule(true,async(current,obsolete)=>{
  await Promise.race([slow,obsolete]);
  if(current())visible.push("old");
 });
 await queue.schedule(true,async()=>{visible.push("new");});
 release();await stale;
 expect(visible).toEqual(["new"]);
});

test("面板交付由目标绑定唤醒，编辑保护仅归所有者",async()=>{
 const a=registerViewSession(mounted,"zh",0,async()=>mounted,()=>{},async<T,>()=>mounted as T);
 const task={...mounted,surfaceId:"b",moduleKey:"journal"};
 const b=registerViewSession(task,"zh",0,async()=>task,()=>{},async<T,>()=>task as T);
 const protect=editorProtection(mounted);
 protect(true);
 expect(a.protected()).toBe(true);expect(b.protected()).toBe(false);
 const delivery=deliverTo({moduleKey:"journal",viewKey:"main"});
 b.bind(async()=>{},async()=>true);
 expect((await delivery).surfaceId).toBe("b");
 protect(false);expect(a.protected()).toBe(false);a.close();b.close();
});

test("宿主按声明去重首屏读取，分离授权、安装、版本与写入",async()=>{
 invalidatePages();
 const source={...mounted,moduleKey:"example",viewScope:"installation",accessGeneration:1,readOperations:["rows","draft"]};
 const key=pageKey(source,"example/rows",{});
 expect(!!key).toBe(true);
 for(const change of [{contentRevision:3},{viewScope:"next"},{accessGeneration:2},{readOnly:true},{trustedBuiltin:false}])expect(pageKey({...source,...change},"example/rows",{})===key).toBe(false);
 expect(pageKey(source,"example/save",{})).toBe(undefined);
 expect(pageKey(source,"example/draft",{})).toBe(undefined);
 expect(pageValue({contentBase64:""})).toBe(undefined);
 let calls=0;
 const open=()=>connectView({...source},"zh",0,async()=>source,()=>{},async<T,>(op:string)=>op.endsWith("invoke")?{items:[++calls]} as T:source as T);
 const a=open();await Promise.all([a.operation("rows"),a.operation("rows")]);a.close();
 const b=open();expect(await b.operation("rows")).toEqual({items:[1]});
 await b.operation("save");await b.operation("save");expect(calls).toBe(3);
 invalidatePages();await b.operation("rows");expect(calls).toBe(4);b.close();
});

test("摘要重挂复用完整首屏，手动刷新、换权、内容广播强制核对",async()=>{
 const source={...mounted,viewScope:"installation",accessGeneration:2};
 let count=0;
 const load=async()=>({items:[{id:"1",title:String(++count)}]});
 for(const force of [false,false,true])await summaryPage(source,"today",force,load);
 expect(count).toBe(2);
 await summaryPage({...source,accessGeneration:3},"today",false,load);
 invalidatePages("tasks");await summaryPage(source,"today",false,load);
 expect(count).toBe(4);
 invalidatePages();
});

test("站点图标不可用时复用回退状态，失效后重新读取",async()=>{
 invalidatePages();
 const source={...mounted,moduleKey:"launcher",viewScope:"active",readOperations:["icon"]};
 let calls=0;
 const open=()=>connectView(source,"zh",0,async()=>source,()=>{},async<T,>(key:string)=>{
  if(key.endsWith("invoke")){calls++;throw {code:"capability_unavailable"};}
  return source as T;
 });
 const icon={source:"custom",id:"a"};
 const first=open();
 await first.operation("icon",icon).catch(()=>{});first.close();
 const next=open();expect(await next.operation("icon",icon)).toBe(null);expect(calls).toBe(1);
 invalidatePages("launcher");await next.operation("icon",icon).catch(()=>{});
 expect(calls).toBe(2);next.close();invalidatePages();
});

test("按域分发、合并序号和隐藏积压，撤权控制不随内容挂起",async()=>{
 const calls:string[]=[],received:number[]=[],other:string[]=[];
 const old=globalThis.requestAnimationFrame;
 let paint!:(time:number)=>void;
 globalThis.requestAnimationFrame=callback=>{paint=callback;return 1;};
 const create=(moduleKey:string)=>{
  const surface={...mounted,surfaceId:moduleKey,moduleKey,accessGeneration:2};
  return registerViewSession(surface,"zh",0,async()=>surface,()=>{},async<T,>()=>{calls.push(moduleKey);return surface as T;});
 };
 const task=create("tasks"),note=create("notes");
 try{
  await new Promise(resolve=>setTimeout(resolve,1));
  calls.length=0;
  task.onDomainChange(changes=>received.push(...changes.map(row=>row.revision*10+row.serverSeq)),"task");
  note.onDomainChange(()=>other.push("wrong"));
  const monitor=controlMonitor(),first=monitor();
  expect(first.ids).toEqual(["tasks","notes"]);
  first.accept("a",first.ids.map(surfaceId=>({surfaceId,navigating:false,dialog:false})),2);
  const idle=monitor();
  expect(idle.ids).toEqual([]);
  expect(idle.accept("a",[],2)).toBe(false);
  expect(monitor().accept("b",[],2)).toBe(true);
  expect(monitor().ids).toEqual(first.ids);
  task.visible(false);
  const event={domain:"tasks",type:"task",entityId:"x",revision:2,serverSeq:7,origin:"sync"};
  await pollViews([event]);
  await pollViews([{...event,revision:3,serverSeq:0,origin:"local"}]);
  expect(calls).toEqual([]);expect(received).toEqual([]);
  task.visible(true);expect(received).toEqual([]);
  paint(16);expect(received).toEqual([]);paint(32);
  expect(received).toEqual([37]);expect(calls).toEqual(["tasks"]);
  expect(other).toEqual([]);
  note.visible(false);
  checkControls(surfaceIds(),[{surfaceId:"tasks",dialog:false,navigating:false}],2);
  expect(calls).toEqual(["tasks","notes"]);
  const buffer=pendingChanges();
  for(let index=0;index<100;index++)buffer.add({...event,entityId:String(index),revision:index});
  expect(buffer.drain()).toEqual([{...event,revision:99,type:"",entityId:""}]);
 }finally{task.close();note.close();globalThis.requestAnimationFrame=old;}
 expect(surfaceIds()).toEqual([]);
});

test("隐藏面板合并变更，重新显示后核对最新版本",async()=>{
 let revision=1;
 const updates:number[]=[],events:string[][]=[];
 const panel=connectView(mounted,"zh",0,async()=>mounted,next=>updates.push(next.contentRevision),async<T,>()=>({...mounted,contentRevision:revision}) as T);
 panel.watchSources(domains=>events.push([...domains]));
 panel.visible(false);
 for(revision=2;revision<=3;revision++){
  panel.changed([{domain:"tasks",type:"task",entityId:"x",revision,serverSeq:0,origin:"local"}],false);
  await panel.refresh();
 }
 expect(updates).toEqual([]);expect(events).toEqual([]);
 const original=globalThis.requestAnimationFrame;
 let paint!:(time:number)=>void;
 try{
  globalThis.requestAnimationFrame=callback=>{paint=callback;return 1;};
  panel.visible(true);
  expect(updates).toEqual([]);
  paint(16);expect(updates).toEqual([]);paint(32);
  expect(updates).toEqual([3]);expect(events).toEqual([["tasks"]]);
 }finally{globalThis.requestAnimationFrame=original;panel.close();}
});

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

test("大文本弹窗跨分片保留代理对和未完成码元",async()=>{
 const original="A".repeat(24575)+"💡尾\ud83d"+"中".repeat(1048576);
 const bytes=new Uint8Array(original.length*2);
 const units=new Uint16Array(bytes.buffer);
 for(let i=0;i<original.length;i++)units[i]=original.charCodeAt(i);
 const session=await DialogSession.open(async(action,input)=>{
  expect(action).toBe("read");
  if(!input?.part)return {ok:true,result:{revision:2,textEncoding:"utf16le",textBytes:bytes.length,valuesBytes:0,prompt:{kind:"editor"}}};
  expect(input.revision).toBe(2);
  const offset=Number(input.offset);
  const chunk=bytes.subarray(offset,offset+49152);
  let content="";
  for(let i=0;i<chunk.length;i+=4096)content+=String.fromCharCode(...chunk.subarray(i,i+4096));
  return {ok:true,result:{offset,totalBytes:bytes.length,contentBase64:btoa(content)}};
 });
 expect(session.saved.text===original).toBe(true);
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

test("停用后拒绝旧命令，选择或取消只结算一次",async()=>{
 const calls:string[]=[];
 let described=mounted;
 function session(){
  return connectView({...mounted},"zh",0,async()=>mounted,()=>{},async<T,>(op:string)=>{
   calls.push(op);
   return (op.endsWith(".menu.open")?{id:"menu",items:[{key:"open",title:{zh:"打开",en:"Open"}}]}:described) as T;
  });
 }
 const revoked=session(),stale=await revoked.menu(["open"],{});
 revoked.isolate();
 await stale.choices[0].press!();
 expect(calls.filter(call=>call.endsWith(".menu.invoke")).length).toBe(0);
 revoked.close();
 const changed=session(),oldChoice=await changed.menu(["open"],{});
 described={...mounted,accessGeneration:2,readOnly:true};
 await changed.refresh();
 described=mounted;
 await changed.refresh();
 await oldChoice.choices[0].press!();
 expect(calls.filter(call=>call.endsWith(".menu.invoke")).length).toBe(0);
 changed.close();
 const current=session(),choice=await current.menu(["open"],{});
 await choice.choices[0].press!();
 await choice.choices[0].press!();
 await choice.cancel();
 const cancelled=await current.menu(["open"],{});
 await cancelled.cancel();
 await cancelled.choices[0].press!();
 expect(calls.filter(call=>call.endsWith(".menu.invoke")).length).toBe(1);
 expect(calls.filter(call=>call.endsWith(".menu.close")).length).toBe(1);
 current.close();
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

test("三十面板随宿主源域切换，隐藏合并且旧投影失效",async()=>{
 const old=globalThis.requestAnimationFrame;
 let paint!:(time:number)=>void;
 globalThis.requestAnimationFrame=callback=>{paint=callback;return 1;};
 const seen:string[]=[];
 const surfaces=Array.from({length:30},(_,index)=>({...mounted,surfaceId:"panel"+index,moduleKey:"board"+index,accessGeneration:1,viewScope:"scope"+index,sourceRevision:"a",sourceDomains:["accounting","notes","tasks"]}));
 const panels=surfaces.map((surface,index)=>{
  const session=registerViewSession(surface,"zh",0,async()=>surface,()=>{},async<T,>()=>surfaces[index] as T);
  session.watchSources((domains,all)=>seen.push(all?"refresh":[...domains].join()));
  return session;
 });
 const row=(domain:string,revision=1)=>({domain,type:"item",entityId:"x",revision,serverSeq:0,origin:"local"});
 try{
  await new Promise(resolve=>setTimeout(resolve,1));
  const hidden=panels[0];
  hidden.visible(false);
  const page=hidden.projection<string[]>("grid","month");
  page.save(["old"]);
  expect(page.peek()).toEqual(["old"]);
  await pollViews([row("journal")]);
  expect(seen.length).toBe(0);
  await pollViews(Array.from({length:800},(_,i)=>row("accounting",i)));
  expect(seen.length).toBe(29);
  expect(seen.every(value=>value==="accounting")).toBe(true);
  page.save(["late"]);
  expect(hidden.projection("grid","month").peek()).toBe(undefined);
  hidden.visible(true);paint(1);paint(2);
  expect(seen.length).toBe(30);
  seen.length=0;
  surfaces[0]={...surfaces[0],sourceDomains:["new-provider"],sourceRevision:"b"};
  checkControls(["panel0"],[{surfaceId:"panel0",dialog:false,navigating:false,sourceRevision:"b"}],1);
  await new Promise(resolve=>setTimeout(resolve,1));
  expect(seen).toEqual(["refresh"]);
  seen.length=0;
  await pollViews([row("accounting")]);
  expect(seen.length).toBe(29);
  await pollViews([row("new-provider")]);
  expect(seen[29]).toBe("new-provider");
 }finally{
  for(const panel of panels)panel.close();
  globalThis.requestAnimationFrame=old;
  invalidatePages();
 }
});
