import {test,expect} from "nsh/test";
import {categoryStatistics,trendStatistics,currencyDecimal} from "./summary-statistics";
import {resourceTile,resourceDisplay} from "./shared-controls";
import {notificationCenter,instantFeedback,type Notice,type NoticeInvoke} from "./notification-feed";
test("已展开摘要静默核对时保留第二页，切换范围拒绝迟到页",async()=>{
 const list=summaryList(()=>{});
 const row=(id:string)=>({id,title:id});
 const page=(version:string)=>({items:[row("1"+version)],next:async()=>({items:[row("2"+version)]})});
 await list.refresh("a",true,async()=>page("a"));
 await list.more();
 let release!:()=>void;
 const pending=list.refresh("a",true,async()=>{
  await new Promise<void>(resolve=>{release=resolve;});
  return page("b");
 });
 expect(list.state().rows).toEqual([row("1a"),row("2a")]);
 release();await pending;
 expect(list.state().rows).toEqual([row("1b"),row("2b")]);
 const stale=list.refresh("a",true,async()=>{await new Promise<void>(resolve=>{release=resolve;});return page("c");});
 await list.refresh("b",true,async()=>page("d"));
 release();await stale;
 expect(list.state().rows).toEqual([row("1d")]);
});
test("同一范围的连续失效只追加一次，权限丢失立刻隔离",async()=>{
 const list=summaryList(()=>{});
 const page=(id:string)=>({items:[{id,title:id}]});
 await list.refresh("scope",true,async()=>page("first"));
 let respond!:(value:ReturnType<typeof page>)=>void,calls=0;
 const first=list.refresh("scope",true,()=>new Promise(resolve=>{calls++;respond=resolve;}));
 const updates=Array.from({length:12},(_,index)=>list.refresh("scope",true,async()=>{calls++;return page(String(index));}));
 expect(list.state().phase).toBe("ready");
 expect(list.state().rows).toEqual(page("first").items);
 respond(page("obsolete"));await Promise.all([first,...updates]);
 expect(calls).toBe(2);expect(list.state().rows).toEqual(page("11").items);
 await list.refresh("scope",false,async()=>page("forbidden"));
 expect(list.state().rows).toEqual([]);
});
import {paletteColors,resourceIconPixels,resourceImage,sidebarSize,listWindow,horizontalSwipe,summaryList} from "./shared-controls";
import {documentImage,applicationImage} from "./document-images";
test("三份通知列表独立翻页，重复条目不追加，已读和来源路由不当成即时反馈",async()=>{
 const keys:string[]=[],item=(jobId:string):Notice=>({jobId,provider:"tasks",state:"pending",fireAt:0,deliveryState:"accepted",status:"accepted",payload:{title:{en:"one",zh:"一"},body:{en:"",zh:""}}});
 const invoke:NoticeInvoke=async<T>(key:string,input:Record<string,unknown>)=>{keys.push(key);if(key==="list")return {items:input.cursor?[item("a"),item("b")]:[item("a")],unreadCount:1,unconfirmedCount:0,nextCursor:input.cursor?null:"next",coverageUntil:1000,errors:[]} as T;
 if(key==="open")return (input.jobId==="a"?{center:true,jobId:"a"}:{moduleKey:"tasks",viewKey:"home"}) as T;
 if(key==="conflicts")return {count:2,items:[]} as T;return {} as T;};
 const center=notificationCenter(invoke);for(const feed of ["pending","upcoming","history"] as const)await center.list(feed);
 await center.list("pending",true);expect(center.current("pending")?.items.map(entry=>entry.jobId)).toEqual(["a","b"]);
 await center.markRead(item("a"));expect(center.current("pending")?.items.length).toBe(1);expect(center.current("history")?.items.length).toBe(1);
 expect((await center.conflicts(500,"tasks","a")).count).toBe(2);
 const opened:string[]=[];for(const key of ["a","b"])await center.open({jobId:key},async route=>{opened.push(route.moduleKey!);},id=>opened.push(id!));expect(opened).toEqual(["a","tasks"]);
 expect(keys).toEqual(["list","list","list","list","dismiss","conflicts","open","open"]);
});
test("Toast 去重更新暂停续计，常驻与隐藏队列无定时器",()=>{
 let now=0,serial=0;const alarms=new Map<number,()=>void>();const feedback=instantFeedback(()=>{},()=>now,((run:()=>void)=>{alarms.set(++serial,run);return serial;}) as typeof setTimeout,((id:number)=>alarms.delete(id)) as typeof clearTimeout);
 const id=feedback.show("一次",{key:"save"});now=1500;feedback.pause(id,"hover",true);expect(feedback.visible()[0].remaining).toBe(2500);expect(alarms.size).toBe(0);
 expect(feedback.show("两次",{key:"save"})).toBe(id);feedback.pause(id,"hover",false);feedback.show("出错",{tone:"error"});feedback.show("进度",{tone:"progress"});feedback.show("排队");expect(feedback.visible().length).toBe(3);expect(alarms.size).toBe(1);
 feedback.close(id);expect(alarms.size).toBe(1);feedback.dispose();expect(alarms.size).toBe(0);
});
test("语义图、原件 emoji 与 app-icon 资源不交叉回退",()=>{
 expect(documentImage("reeflat-account").kind).toBe("semantic");expect(documentImage("🌊").kind).toBe("emoji");expect(()=>documentImage("app-icon.webp")).toThrow("invalid_document_icon");
 expect(applicationImage({installationId:"a",revision:"b",icon:"reeflat-account"},()=>{throw Error("wrong identity");})).toBeUndefined();expect(resourceIconPixels(17,2)).toBe(48);
 expect(resourceImage(null)).toBe(null);expect(()=>resourceImage({pngBase64:"not image"})).toThrow("invalid_resource_icon");
});
test("虚拟行实测大小、边缘手势、键盘分隔与有界色板",()=>{
 expect(paletteColors("#ABCDEF #abcdef rgba(0) #000000")).toEqual(["#abcdef","#000000"]);
 const names=Array.from({length:100},(_,i)=>String(i));const range=listWindow(names,new Map([["0",88]]),880,88);expect(range.first).toBe(13);expect(range.end).toBe(28);
 const bar=sidebarSize("tasks-sidebar",400);expect(bar.key(180,"End")).toBe(220);expect(bar.key(180,"ArrowLeft",true)).toBe(140);expect(sidebarSize("tasks-sidebar",400,120,600,"start").drag(160,25)).toBe(135);
 let stamp=0;const swipes:string[]=[];const swipe=horizontalSwipe(side=>swipes.push(side),()=>stamp);swipe.begin(1,10,0,230);expect(swipe.move(1,110,1)).toBe(false);swipe.begin(2,30,20,230);expect(swipe.move(2,110,26)).toBe(true);swipe.finish(2,112);expect(swipes).toEqual(["right"]);expect(swipe.suppress()).toBe(true);stamp=201;expect(swipe.suppress()).toBe(false);
});
test("原记账统计取八项倒序、货币小数与自然月数据",()=>{
 const rows=new Map(Array.from({length:10},(_,index)=>["分类"+index,BigInt(index*5)] as const));
 const summary=categoryStatistics(rows,"CNY");
 expect(summary.map(row=>row.label)).toEqual(["分类2","分类3","分类4","分类5","分类6","分类7","分类8","分类9"]);
 expect(summary[0].amount).toBe("0.10");expect(currencyDecimal(-12n,"JPY")).toBe("-12");
 const months=trendStatistics("2024-02",new Map([["2024-02-29",{income:500n,expense:27n}]]),"CNY");
 expect(months.length).toBe(29);expect(months.at(-1)).toEqual({label:"29",income:"5.00",expense:"0.27"});
 expect(resourceDisplay({flow:"column",iconSize:"large"})).toEqual({flow:"column",iconSize:"large",sort:"default",descending:false});
 expect(resourceTile(48,4,12)).toEqual({width:104,height:102});
});
test("权限变化使尚在等待的摘要结果失效，续载失败不抹旧行",async()=>{
 const list=summaryList(()=>{});let respond!:(page:{items:{id:string;title:string}[]})=>void;
 const late=list.refresh("a",true,()=>new Promise(resolve=>{respond=resolve;}));await list.refresh("b",false,async()=>({items:[]}));respond({items:[{id:"private",title:"旧范围"}]});await late;expect(list.state().rows).toEqual([]);
 await list.refresh("b",true,async()=>({items:[{id:"1",title:"一"}],next:async()=>{throw Error("offline");}}));await list.more();expect(list.state().phase).toBe("failed");expect(list.state().rows.length).toBe(1);
});
