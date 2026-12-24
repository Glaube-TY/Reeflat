import {test,expect,open} from "nsh/test";
import {type HomeLayout,columns,homeWidth,mobileHome,homeSizeError,homeRequest,openingQueue,retryDelay,refreshCards,layoutUpdate,mayRelease,leavePage,visit,pullDistance,pullPhase,eligiblePull} from "./mobile-home";
import {matchEntries,restoreSearchFocus,searchBatch,debounceMs,roundBudgetMs,requestTimeoutMs,type SearchGroup} from "./mobile-search";
import {acceptsTheme} from "./workbench";

test("首页内宽断点、布局容量、共享冲突",()=>{
 expect([349,348,347,285,284,283].map(width=>columns(homeWidth(width)))).toEqual([5,5,4,4,4,3]);
 expect(homeWidth(900)).toBe(600);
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
   await app.press("id:清空首页");await app.waitFor("id:confirmation");await app.press("id:confirmation >> id:清空首页");await app.press("text:保存");
   await app.waitUntil(()=>requests===1);
   if(elsewhere){await app.waitFor("text:其他设备已修改首页，请刷新后核对。");expect(app.shows("text:保存")).toBe(true);}
   else{await app.waitUntil(()=>!app.shows("text:保存"));expect(layout.icons).toEqual([]);expect(app.shows("text:其他设备已修改首页，请刷新后核对。")).toBe(false);}
  }finally{app.dispose();}
 }
});
