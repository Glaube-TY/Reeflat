import {test,expect,open} from "nsh/test";
import {streamWindow,type WindowRequest,type WindowPage} from "./StreamList";

test("十万条正反取页、末键回收与按可见行刷新",async()=>{
 for(const population of [0,1,15,16,17,1000,10000,100000]){
  const model=streamWindow<number>(String);
  let calls=0,peak=0;
  const reader=async({cursor,around}:WindowRequest)=>{
   calls++;
   const first=around?Math.floor(Number(around)/16)*16:Number(cursor?.slice(1)??0);
   const items=Array.from({length:Math.min(16,population-first)},(_,index)=>first+index);
   return {items,nextCursor:first+16<population?"n"+(first+16):null,previousCursor:first?"p"+(first-16):null};
  };
  await model.start(reader);
  expect(calls).toBe(1);
  let end=model.rows().length;
  peak=end;
  while(model.more()){
   const before=calls;
   await Promise.all([model.next(),model.next(),model.next()]);
   if(calls!==before+1||model.error())throw Error("unexpected_read");
   const rows=model.rows();
   peak=Math.max(peak,rows.length);
   if(rows.some((n,i)=>i>0&&n!==rows[i-1]+1))throw Error("order");
   end=rows.at(-1)!+1;
  }
  expect(end).toBe(population);
  expect(peak<=80).toBe(true);
  if(model.back()){
   const last=model.rows()[0];
   await model.previous();
   expect(model.rows()[0]).toBe(last-16);
   const visible=last+10,prior=calls;
   model.mark(String(visible));
   await model.refresh();
   expect([calls-prior,model.rows().includes(visible)]).toEqual([1,true]);
   await model.previous();
   await model.next();
   expect(model.error()).toBeUndefined();
  }
  console.log("LIST_WINDOW",JSON.stringify({population,peak,calls}));
  model.reset();
  expect(model.rows()).toEqual([]);
 }
},30000);

test("旧读迟到、取消、重试、循环与重复项不改变有效窗口",async()=>{
 const model=streamWindow<string>(s=>s);
 let complete!:(page:WindowPage<string>)=>void,old!:AbortSignal;
 const first=model.start(({signal})=>new Promise(resolve=>{old=signal;complete=resolve;}));
 await Promise.resolve();
 let calls=0;
 const read=async({cursor}:WindowRequest)=>{
  if(!cursor)return {items:["B"],nextCursor:"1"};
  if(++calls===1)throw Error("interrupted");
  return {items:["C"],nextCursor:"2"};
 };
 await model.start(read);
 expect(old.aborted).toBe(true);
 complete({items:["A"]});await first;
 await model.next();
 expect((model.error() as Error).message).toBe("interrupted");
 expect(model.rows()).toEqual(["B"]);
 await model.retry();
 expect(model.rows()).toEqual(["B","C"]);
 await model.next();
 expect((model.error() as Error).message).toBe("cursor_loop");
 expect(model.rows()).toEqual(["B","C"]);
 await model.start(async()=>({items:["C","C"]}));
 expect((model.error() as Error).message).toBe("invalid_page");
 expect(model.rows()).toEqual([]);
});

test("仅支持前进游标的第三方能回看相邻页且不重放全量",async()=>{
 const model=streamWindow<string>(s=>s,3);
 let calls=0;
 await model.start(async({cursor})=>{
  calls++;
  const offset=Number(cursor??0);
  return {items:[String(offset)],nextCursor:String(offset+1)};
 });
 for(let i=0;i<100;i++)await model.next();
 expect(model.rows()).toEqual(["98","99","100"]);
 await model.previous();
 expect(model.rows()).toEqual(["97","98","99"]);
 await model.next();
 expect([calls,model.rows()[0]]).toEqual([103,"98"]);
});

test("同键替换、上方增高、头插和裁窗保持读位，末尾独立追随",async()=>{
 const app=await open("./StreamListWitness.tsx",{width:560,height:224,platform:"windows"});
 try{
  await app.press("id:jump");
  await app.waitFor("id:row-5");
  const top=app.layout("id:row-5")!.y;
  const bottom=app.layout("id:reply-19")!.y;
  for(const action of ["grow","replace","prepend","trim","append"]){
   await app.press("id:"+action);
   expect(app.layout("id:row-5")?.y).toBe(top);
  }
  expect(app.layout("id:reply-20")?.y).toBe(bottom);
  expect(app.shows("text:updated")).toBe(true);
 }finally{app.dispose();}
});
