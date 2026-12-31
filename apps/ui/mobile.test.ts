import {test,expect,open} from "nsh/test";
import {type HomeLayout,bentoLayout,bentoVisible,summaryMetrics,columns,homeWidth,mobileHome,homeSizeError,homeRequest,openingQueue,retryDelay,refreshCards,layoutUpdate,mayRelease,leavePage,visit,pullDistance,pullPhase,eligiblePull} from "./mobile-home";
import {matchEntries,restoreSearchFocus,searchBatch,debounceMs,roundBudgetMs,requestTimeoutMs,type SearchGroup} from "./mobile-search";
import {acceptsTheme} from "./workbench";

test("首页内宽断点、布局容量、共享冲突",()=>{
 expect([349,348,347,285,284,283].map(width=>columns(homeWidth(width)))).toEqual([5,5,4,4,4,3]);
 expect(homeWidth(900)).toBe(600);
 expect([392,360,300].map(width=>columns(homeWidth(width),1.3))).toEqual([5,4,3]);
 const card={...mobileHome.cards[0],options:{keyword:"文".repeat(1500)}};
 expect(homeSizeError({...mobileHome,cards:[card]})).toBe(card.id);
 const conflict={heads:["a","b"],fingerprint:"f",branches:[]};
 const snapshot={value:mobileHome,state:"v",conflict};
 expect(homeRequest(snapshot,mobileHome,"r").resolution).toEqual({heads:conflict.heads,fingerprint:"f"});
 expect(()=>homeRequest(snapshot,{...mobileHome,tabs:mobileHome.icons},"r")).toThrow("invalid_argument");
});

test("首页读取期间相同布局不误报编辑，实际变动仍保护草稿",()=>{
 const current={value:mobileHome,state:"one"};
 const changed={...current,state:"two"};
 expect(layoutUpdate(current,{...current},true)).toBe("unchanged");
 expect(layoutUpdate(current,changed,true)).toBe("deferred");
 expect(layoutUpdate(current,changed,false)).toBe("apply");
 expect(layoutUpdate(current,{...current,conflict:{heads:[],fingerprint:"c",branches:[]}},true)).toBe("deferred");
});
test("桌面首批三块并行，其余排队",async()=>{
 const queue=openingQueue(3);
 let running=0,maximum=0;
 await Promise.all([1,2,3,4].map(()=>new Promise<void>(resolve=>queue(async()=>{
  maximum=Math.max(maximum,++running);
  await Promise.resolve();
  running--;resolve();
 }))));
 expect(maximum).toBe(3);
});

test("便当盒按系统字号与视口预算整行摘要，实测边界决定可见性",()=>{
 const normal=bentoLayout("W",360,760,1),large=bentoLayout("W",360,760,1.35),short=bentoLayout("W",360,420,1.35);
 const {heading,row}=summaryMetrics(1.35);
 expect(summaryMetrics(.8).row).toBe(48);
 expect([normal.rows,large.rows,short.rows]).toEqual([3,3,2]);
 expect(large.height>normal.height).toBe(true);
 expect(short.height).toBe(heading+2*row+2);
 expect([1,1.35].map(scale=>bentoLayout("S",360,760,scale).width)).toEqual([174,360]);
 const box={top:20,height:large.height};
 expect(bentoVisible(undefined,box,0,420)).toBe(false);
 expect(bentoVisible(80,undefined,0,420)).toBe(false);
 expect(bentoVisible(80,box,0,100)).toBe(false);
 expect(bentoVisible(80,box,100+normal.height,420)).toBe(true);
 expect(bentoVisible(80,box,100+large.height,420)).toBe(false);
});

test("大字便当盒实挂载后跨宽度重排，摘要与标题保留可用空间",async()=>{
 const card=mobileHome.cards[1],title={zh:"待办",en:"Tasks"};
 const layout:HomeLayout={schema:1,icons:["tasks/main"],cards:[card],tabs:[]};
 const views=[{key:"main",title,role:"primary",hosts:["mobilePage"]},{key:"today",title,role:"secondary",hosts:["mobileBento"],targetViewKey:"main",bento:{sizes:["S","W"]}}];
 const plugin={key:"tasks",name:title,installed:true,enabled:true,registered:true,trustedBuiltin:true,bundled:true,views};
 const surface={moduleKey:"tasks",viewKey:"today",mount:"mobileBento",cardId:card.id,surfaceId:"today",sessionId:"session",generation:1,contentRevision:1,trustedBuiltin:true,readOnly:false};
 let opened=0;
 const app=await open("./App.tsx",{width:392,height:840,platform:"android",fontScale:1.35,host:{handlers:{
  ready:()=>JSON.stringify({mobile:true,android:true,safe:false,theme:"kestrel-web",language:"zh",mode:"light",spaceName:"Example"}),
  command:(packet:unknown)=>{
   const {id,operationId}=JSON.parse(String(packet));
   let result:unknown={items:[],unreadCount:0,totalCount:0,nextCursor:null};
   if(operationId==="platform.workspaces.read")result={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{},panels:[]};
   if(operationId==="platform.plugins.list")result={items:[plugin]};
   if(operationId==="platform.settings.shared.read")result={state:"one",value:layout};
   if(operationId==="platform.views.open"){opened++;result=surface;}
   if(operationId==="platform.views.describe")result=surface;
   if(operationId.startsWith("platform.events."))result={subscriptionId:"stream",sequence:0,kind:operationId.endsWith("subscribe")?"snapshot":"idle",value:[]};
   return JSON.stringify({ok:true,id,result});
  }
 }}});
 try{
  await app.waitFor("text:今天没有待办");
  const bounds=()=>app.layout("id:bento-"+card.id)!;
  expect([bounds().width,bounds().height]).toEqual([360,178]);
  expect(app.layout("role:button[今日待办]")!.height>=48).toBe(true);
  await app.setViewport(520,840);
  await app.waitUntil(()=>bounds().width===238);
  expect(opened).toBe(1);
 }finally{app.dispose();}
});

test("卡片打开与摘要刷新并发、保护及恢复错峰",async()=>{
 const queue=openingQueue(),after:(()=>void)[]=[];
 let active=0,maximum=0;
 const job=async()=>{maximum=Math.max(maximum,++active);await Promise.resolve();active--;return true;};
 await Promise.all([1,2,3,4].map(()=>new Promise<void>(resolve=>queue(async()=>{await job();after.push(resolve);resolve();}))));
 expect(maximum).toBe(2);expect(after.length).toBe(4);
 expect(await refreshCards([job,job,job,async()=>false])).toBe(1);
 expect(maximum).toBe(2);
 expect([0,1,2,3,4].map(retryDelay)).toEqual([0,42,84,126,126]);
 expect([mayRelease(false,false,4999),mayRelease(true,false,5000),mayRelease(false,true,5000),mayRelease(false,false,5000)]).toEqual([false,false,false,true]);
});

test("搜索提交、折叠、自动三页、旧轮取消与焦点恢复",async()=>{
 expect([debounceMs,roundBudgetMs,requestTimeoutMs]).toEqual([200,1500,8000]);
 const source={pluginKey:"one",sourceKey:"all",state:"v"};
 const items=Array.from({length:6},(_,i)=>({id:String(i),title:"A"+i,version:"v",field:"title" as const}));
 const groups:SearchGroup[]=[];
 let count=0;
 const batch=searchBatch([source],"a","zh",async request=>{
  expect(request.limit).toBe(5);count++;
  return count<=3?{items:[],nextCursor:String(count),preparing:true}:{items};
 },(_,group)=>groups.push(group));
 expect(count).toBe(0);batch.start();
 for(let i=0;i<16;i++)await Promise.resolve();
 expect(count).toBe(3);expect(groups.at(-1)?.incomplete).toBe(true);
 batch.more(source);await Promise.resolve();await Promise.resolve();
 expect(groups.at(-1)?.visible).toBe(5);
 batch.more(source);expect(groups.at(-1)?.visible).toBe(10);batch.close();
 let aborted=false;
 const old=searchBatch([source],"a","en",async(_,signal)=>{signal.addEventListener("abort",()=>aborted=true);return {items};},()=>{});
 old.start();old.close();expect(aborted).toBe(true);
 expect(matchEntries([{route:"a",labels:["xyz"]},{route:"b",labels:["y"]}],"y")[0].route).toBe("b");
 const order:string[]=[],node=(name:string)=>({focus:()=>order.push(name)});
 const nodes=new Map([["hit",node("hit")],["row",node("row")]]);
 for(const key of ["hit","row","input"]){restoreSearchFocus("hit","row",nodes,node("input"));nodes.delete(key);}
 expect(order).toEqual(["hit","row","input"]);
});

test("返回遇到未保存输入仅提示，写入中等待，主题版本不回退",()=>{
 let closed=0,prompts=0;
 const pending=new Map([["about",()=>true]]);
 const back=(writing:Set<string>)=>leavePage(pending,writing,()=>closed++,()=>prompts++);
 back(new Set(["about"]));back(new Set());expect([closed,prompts]).toEqual([0,1]);
 pending.clear();back(new Set());expect(closed).toBe(1);
 expect(visit(["root","general","sync"],"general")).toEqual(["root","general"]);
 const next={context:"second",preferences:{revision:2,id:null,globalThemeKey:"new",workspaceSidebarVisible:true,panelHeadersVisible:true}};
 expect([acceptsTheme("first",0,next),acceptsTheme("second",3,next),acceptsTheme("second",1,next)]).toEqual([false,false,true]);
});

test("下拉阻尼、子滚动、横向、取消及多指",()=>{
 expect(pullDistance(8)).toBe(0);
 expect(pullDistance(96)).toBe(96*(1-Math.exp(-1)));
 expect([pullPhase(85),pullPhase(86)]).toEqual(["pulling","armed"]);
 expect([eligiblePull(0,96,0,1,false),eligiblePull(0,96,2,1,false),eligiblePull(96,96,0,1,false),eligiblePull(0,96,0,1,true),eligiblePull(0,96,0,2,false)]).toEqual([true,false,false,false,false]);
});

test("手机热切和字号变化保留整格标签，设置分组返回与粗指针热区独立于窗宽",async()=>{
 for(const [mobile,coarse,width] of [[true,true,392],[false,false,660],[false,true,1000]] as const){
  const title={zh:"AI 助理",en:"Assistant"};
  const plugin={key:"assistant",name:title,installed:true,enabled:true,registered:true,trustedBuiltin:true,bundled:true,views:[{key:"main",title,role:"primary",hosts:["mobilePage"]}]};
  const app=await open("./App.tsx",{width,height:840,platform:"windows",fontScale:mobile?1.3:1,colorScheme:"light",host:{handlers:{
   ready:()=>JSON.stringify({browser:true,mobile,coarse,safe:false,theme:"kestrel-web",language:"zh",mode:"system"}),
   command:(packet:unknown)=>{
    const {id,operationId}=JSON.parse(String(packet));
    let result:unknown={items:[],unreadCount:0};
    if(operationId==="platform.workspaces.read")result={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{workspaceSidebarVisible:true},panels:[]};
    if(operationId==="platform.plugins.list")result={items:[plugin]};
    if(operationId==="platform.settings.shared.read")result={state:"local",value:{schema:1,icons:["assistant/main"],cards:[],tabs:[]}};
    if(operationId==="platform.ui.sidebars.read")result={widths:{}};
    return JSON.stringify({ok:true,id,result});
   }
  }}});
  try{
   if(mobile){
    await app.waitFor("id:home-search");
    expect(app.layout("id:home-search")!.height).toBe(48);
    for(const mode of ["dark","light"] as const){
     await app.setColorScheme(mode);
     await app.waitFor("text:AI 助理");
     expect(app.layout("text:AI 助理")!.width).toBe(72);
    }
    await app.press("label:设置");
    await app.waitFor("id:mobile-category-general");
    const first=app.layout("id:mobile-category-general")!,last=app.layout("id:mobile-category-extensions")!;
    expect(first.height>=48).toBe(true);
    expect(app.layout("id:mobile-category-agent")!.y-first.y).toBe(first.height);
    expect(app.layout("id:mobile-category-data")!.y-last.y-last.height).toBe(16);
    await app.press("id:mobile-category-general");
   }else{
    await app.waitFor("id:设置");
    await app.press("id:设置");
    if(width<=780)await app.press("id:settings-tab-general");
   }
   await app.waitFor("role:combobox[语言]");
   expect(app.layout("role:combobox[语言]")!.height>=48).toBe(coarse);
   if(mobile){
    const back=app.layout("label:返回")!;
    expect([back.height,app.layout("id:mobile-heading")!.x-back.x-back.width]).toEqual([48,8]);
    await app.press("label:返回");
    await app.waitFor("id:mobile-category-general");
   }
  }finally{app.dispose();}
 }
});

test("手机首页保存成功正常返回，另一端改动保留编辑页和核对提示",async()=>{
 for(const elsewhere of [false,true]){
  const base:HomeLayout={schema:1,icons:["notes/main"],cards:[],tabs:[]},title={zh:"笔记",en:"Notes"};
  let state="local",layout=base,requests=0;
  const view={key:"main",title,role:"primary",hosts:["mobilePage"],preferredWidth:0.8,preferredHeight:0.8};
  const plugin={key:"notes",name:title,installed:true,enabled:true,registered:true,trustedBuiltin:true,bundled:true,views:[view]};
  const app=await open("./App.tsx",{width:420,height:840,platform:"android",host:{handlers:{
   ready:()=>JSON.stringify({mobile:true,android:true,safe:false,theme:"kestrel-web",language:"zh",mode:"light",spaceName:"Example"}),
   command:(packet:unknown)=>{
    const {id,operationId,input}=JSON.parse(String(packet));
    let result:unknown={items:[],unreadCount:0};
    if(operationId==="platform.workspaces.read")result={context:"ctx",activeWorkspaceId:"w",workspaces:[{id:"w",name:"Example"}],preferences:{},panels:[]};
    if(operationId==="platform.plugins.list")result={items:[plugin]};
    if(operationId==="identity.allocate")result="01000000-0000-7000-8000-000000000004";
    if(operationId==="platform.settings.shared.read")result={state,value:layout};
    if(operationId==="platform.settings.shared.change"){
     requests++;state=elsewhere?"other":"saved";
     if(elsewhere){layout={...base,tabs:["notes/main"]};return JSON.stringify({ok:false,id,code:"stale_state"});}
     layout=input.value;result={state,value:layout};
    }
    return JSON.stringify({ok:true,id,result});
   }
  }}});
  try{
   await app.waitFor("text:编辑首页");await app.press("text:编辑首页");
   await app.waitFor("text:快捷图标");await app.press("text:快捷图标");
   app.onDialog(()=>"清空首页");
   await app.press("id:清空首页");
   await app.waitUntil(()=>app.dialogs().length===1);
   expect(app.dialogs()[0].buttons).toEqual(["取消","清空首页"]);
   await app.press("text:保存");
   await app.waitUntil(()=>requests===1);
   if(elsewhere){await app.waitFor("text:其他设备已修改首页，请刷新后核对。");expect(app.shows("text:保存")).toBe(true);}
   else{await app.waitUntil(()=>!app.shows("text:保存"));expect(layout.icons).toEqual([]);expect(app.shows("text:其他设备已修改首页，请刷新后核对。")).toBe(false);}
  }finally{app.dispose();}
 }
});
