import {test,expect} from "nsh/test";
import {columns,homeWidth,mobileHome,homeSizeError,homeRequest,openingQueue,retryDelay,refreshCards,mayRelease,leavePage,visit,pullDistance,pullPhase,eligiblePull} from "./mobile-home";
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
