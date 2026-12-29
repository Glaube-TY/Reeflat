import {expect,open,test} from "nsh/test";
import {BlockDirectory,streamedDirectory} from "./structure";
import {documentHistory} from "./revisions";
import {mapReadingAnchor,RowHeights} from "./scroll";

test("目录与切片按真实连续差更新，测高随内容或布局失效",()=>{
 const body=Array.from({length:1000},(_,i)=>"段落"+i).join("\n\n"),catalog=new BlockDirectory(body);
 const next=new BlockDirectory(body+"\n\n尾",catalog,{from:body.length,removed:"",inserted:"\n\n尾"});
 expect(next.spliceFrom(catalog)).toEqual([1000,0,1]);
 expect(catalog.range(100,200).spliceFrom(catalog.range(100,200))).toEqual([0,0,0]);
 expect(catalog.range(80,200).spliceFrom(catalog.range(100,200))).toEqual([0,0,20]);
 expect(catalog.outside(1,3,false).spliceFrom(catalog.outside(2,3,false))).toEqual([0,1,1]);
 expect(catalog.outside(0,2,true).spliceFrom(catalog.outside(0,1,true))).toEqual([0,1,1]);
 const row=catalog.at(543),from=row.from+1,edited=new BlockDirectory(body.slice(0,from)+"新"+body.slice(from),catalog,{from,removed:"",inserted:"新"});
 expect(edited.at(543).id).toBe(row.id);
 expect(edited.spliceFrom(catalog)).toEqual([543,1,1]);
 expect(edited.range(0,500).spliceFrom(catalog.range(0,500))).toEqual([0,0,0]);
 expect(edited.spliceFrom(new BlockDirectory("他稿"))).toBeUndefined();
 const heights=new RowHeights();
 heights.set(row,"宽",51);
 expect(heights.get(row,"宽")).toBe(51);
 expect(heights.get(row,"窄")).toBeUndefined();
 expect(heights.get(edited.at(543),"宽")).toBeUndefined();
 const anchor={id:5,version:1,offset:30,inside:6,y:4};
 expect(mapReadingAnchor(anchor,2,10,1,2)).toEqual({...anchor,version:2,offset:31});
 expect(mapReadingAnchor(anchor,2,10,50,0)).toEqual({...anchor,version:2,offset:10,inside:0});
 const undo=documentHistory();
 undo.record({from:1,removed:"",inserted:"新"},10);
 expect(undo.move("一新",false,14)).toBeUndefined();
 expect(undo.move("标题一新",false,8)?.source).toBe("标题一");
});

test("超长表格、标题和围栏按预算切片，保留跨窗定义",()=>{
 const source="# "+"长".repeat(10000)+"\n\n|A|B|\n|---|---|\n"+"|中|🌊|\n".repeat(8000)+"\n~~~ts\n"+"🦉".repeat(20000)+"\n~~~";
 const catalog=new BlockDirectory(source);
 for(let index=0;index<catalog.length;index++){
   const row=catalog.at(index);
   expect(row.source.length<=8192).toBe(true);
   expect(/^[\uDC00-\uDFFF]|[\uD800-\uDBFF]$/.test(row.source)).toBe(false);
 }
 expect(catalog.headings().length).toBe(1);
 expect(catalog.references("[说明][X  Y]",new Map([["x y","[X Y]: note.md"]]))).toBe("[X Y]: note.md");
});

test("相邻窗口先裁后加，两次连续差都保留交集",()=>{
 const lines=Array.from({length:1200},(_,i)=>"段落 "+i+"\n\n");
 const first=lines.slice(0,900).join(""),second=lines.slice(300).join(""),shift=lines.slice(0,300).join("").length;
 const start=new BlockDirectory(first);
 const forward=start.slide(second,-shift)!;
 expect(forward.shared.spliceFrom(start)).toEqual([0,300,0]);
 expect(forward.next.spliceFrom(forward.shared)).toEqual([600,0,300]);
 const back=forward.next.slide(first,shift)!;
 expect(back.shared.spliceFrom(forward.next)).toEqual([600,300,0]);
 expect(back.next.spliceFrom(back.shared)).toEqual([0,0,300]);
 expect(back.next.at(500).id).toBe(start.at(500).id);
 expect(start.slide("另一份",shift)).toBeUndefined();
});

test("流式目录逐片扫描与独立目录一致，首窗接续只刷新有差异的行",()=>{
 const text=("标题\n===\n\n# 第二章\n\n- 一\n\n  子项\n\n- 二\n\n|甲|乙|\n|---|---|\n|1|2|\n\n~~~ts\n# 注释\n~~~\n\n[潮]: wave.md\n\n").repeat(240)+"🦉".repeat(5000);
 const full=new BlockDirectory(text),prefix=new BlockDirectory(text.slice(0,1800));
 for(const size of [7,8192]){
   const push=streamedDirectory();
   for(let i=0;i<text.length;i+=size)push(text.slice(i,i+size),false);
   const result=push("",true)!;
   expect(result.length).toBe(full.length);
   const adopted=new BlockDirectory(text,prefix,undefined,result);
   expect(adopted.spliceFrom(prefix)![0]>=prefix.length-1).toBe(true);
   expect(adopted.references("[潮]")).toBe("[潮]: wave.md");
   for(let i=0;i<full.length;i++){
     const row=adopted.at(i),base=full.at(i);
     if(base.source!==row.source||base.kind!==row.kind||base.from!==row.from||base.to!==row.to)throw Error("row "+i);
   }
 }
});

test("前缀只读接管与实时排版不重建，保住选区与撤销",async()=>{
 const app=await open("./WindowWitness.tsx",{width:860,height:680,platform:"windows",host:{handlers:{ready:true}}});
 async function state(){
   await app.host.send("state");
   return app.host.posts().at(-1)!.data as {bindings:number;writes:number;value:unknown[];tail:string};
 }
 try{
   await app.host.send("source",JSON.stringify({text:"开头",mode:"live",locked:true}));
   await app.host.send("insert","错");
   expect((await state()).writes).toBe(0);
   await app.host.send("source",JSON.stringify({text:"开头\n\n结尾"}));
   await app.host.send("focus",6);await app.wait(64);
   await app.host.send("insert","x");await app.wait(64);
   const initial=await state();
   expect(initial.bindings).toBe(1);expect(initial.writes).toBe(1);
   await app.host.send("layout",true);await app.wait(64);
   expect(await state()).toEqual(initial);
   await app.keyboard.press("mod+z");
   expect((await state()).tail.endsWith("结尾")).toBe(true);
   await app.keyboard.press("mod+y");
   expect((await state()).tail.endsWith("结尾x")).toBe(true);
 }finally{app.dispose();}
});

type Frame={version:number;id:number;offset:number;inside:number;y:number;scroll:number;viewport:number;height:number;reason:string};
test("源码从单窗进入分段后，续写保持原光标和文本",async()=>{
 const app=await open("./WindowWitness.tsx",{width:860,height:680,platform:"windows",host:{handlers:{ready:true}}});
 try{
   const text=("段".repeat(1022)+"\n\n").repeat(63)+"字".repeat(1020)+"终";
   await app.host.send("source",JSON.stringify({text,mode:"source"}));
   await app.host.send("focus",text.length);await app.wait(64);
   await app.host.send("insert","跨过边界");await app.wait(100);
   await app.host.send("insert","尾");await app.host.send("state");
   const state=app.host.posts().at(-1)!.data as {tail:string;value:number[];bindings:number};
   expect(state.tail).toBe("终跨过边界尾");
   expect(state.value[1]).toBe(text.length+5);
   expect(state.bindings).toBe(1);
 }finally{app.dispose();}
},15000);

test("巨段按同宽实测切片校准总高，冷跳末段不扩张滚动范围",async()=>{
 const app=await open("./WindowWitness.tsx",{width:406,height:740,platform:"windows",clock:{},host:{handlers:{ready:true}}});
 const clock=app.clock!;
 clock.pause();
 const text="潮汐观测，风力二级，水温十八度。".repeat(16000);
 async function sample(){
   await clock.runFor(180);
   await app.host.send("frames",1);
   await clock.runFor(25);
   return app.host.posts().at(-1)!.data as {height:number;scroll:number;viewport:number};
 }
 try{
   await app.host.send("source",JSON.stringify({text,mode:"preview"}));
   const initial=await sample();
   await app.host.send("focus",Math.floor(text.length*.9));
   const end=await sample();
   console.log(JSON.stringify({giant:text.length,initial,end}));
   expect(initial.height>100000).toBe(true);
   expect(Math.abs(1-end.height/initial.height)<.03).toBe(true);
   expect(end.scroll/end.height>.8).toBe(true);
   await app.host.send("source",JSON.stringify({text:text.slice(0,2048),mode:"live",locked:true}));
   await clock.runFor(64);
   await app.host.send("source",JSON.stringify({text:text.slice(0,20560),locked:true}));
   await clock.runFor(64);
   await app.host.send("source",JSON.stringify({text}));
   const live=await sample();
   await app.host.send("focus",Math.floor(text.length*.9));
   const active=await sample();
   console.log(JSON.stringify({giant:text.length,live,active}));
   expect(live.height>100000).toBe(true);
   expect(Math.abs(1-active.height/live.height)<.05).toBe(true);
 }finally{app.dispose();}
},15000);

test("巨段首片扣除顶距，后续活动片占满列表视口",async()=>{
 const app=await open("./WindowWitness.tsx",{width:440,height:820,platform:"web",host:{handlers:{ready:true}}});
 try{
   await app.host.send("source",JSON.stringify({text:"潮汐".repeat(8200),mode:"live"}));
   for(const offset of [0,4096,8192,0]){
     await app.host.send("focus",offset);
     await app.wait(160);
     const body=app.layout("id:markdown-body")!,input=app.layout("id:markdown-input")!;
     expect(input.clipped||input.hidden).toBe(false);
     expect(input.height).toBe(body.height-(offset===0?16:0));
     expect(Math.abs(input.y+input.height-body.y-body.height)<=1).toBe(true);
   }
 }finally{app.dispose();}
},15000);

test("三处原生阅读锚点逐帧保持，滚轮连续向下",async()=>{
 const app=await open("./WindowWitness.tsx",{width:860,height:680,platform:"windows",clock:{},host:{handlers:{ready:true}}});
 const clock=app.clock!;
 clock.pause();
 const segments=Array.from({length:1000},(_,i)=>i%100===99?"![潮位](asset.png)":"正文 "+i);
 const text=segments.join("\n\n");
 async function sample(count:number){
   const start=app.host.posts().length;
   await app.host.send("frames",count);
   await clock.runFor(17*count);
   const frames=app.host.posts().slice(start).map(post=>post.data as Frame);
   expect(frames.length).toBe(count);
   return frames;
 }
 try{
   await app.host.send("source",JSON.stringify({text,mode:"preview"}));
   await clock.runFor(100);
   for(const row of [100,500,900]){
     await app.host.send("focus",text.indexOf("正文 "+row+"\n"));
     await clock.runFor(160);
     const start=(await sample(1))[0];
     await app.host.send("media",112);
     const landed=await sample(5);
     await app.host.send("media",48);
     const frames=[start,...landed,...await sample(5)];
     const grown=text.replace("正文 "+(row-2)+"\n","正文 "+(row-2)+" 加高".repeat(100)+"\n");
     await app.host.send("source",JSON.stringify({text:grown}));
     const above=await sample(5);
     await app.host.send("source",JSON.stringify({text}));
     above.push(...await sample(5));
     await app.host.send("source",JSON.stringify({text:text+"\n\n新增尾段"}));
     const appended=await sample(5);
     await app.host.send("source",JSON.stringify({text}));
     appended.push(...await sample(5));
     const motion:Frame[]=[];
     for(let step=0;step<12;step++){
       await app.wheel("id:markdown-preview",{y:20});
       motion.push(...await sample(1));
     }
     console.log(JSON.stringify({row,frames,above,appended,motion}));
     const idle=[...frames,...above,...appended];
     expect(Math.max(...idle.map(frame=>Math.abs(frame.y-start.y)))<=1).toBe(true);
     expect(idle.every(frame=>frame.id===start.id)).toBe(true);
     expect(motion.at(-1)!.scroll>start.scroll).toBe(true);
     for(let index=1;index<motion.length;index++)expect(motion[index].scroll+1>=motion[index-1].scroll).toBe(true);
   }
 }finally{app.dispose();}
},20000);

test("编辑段与前后文共享实测几何，滚动到中间再编辑和切段",async()=>{
 const app=await open("./WindowWitness.tsx",{width:860,height:680,platform:"windows",clock:{},host:{handlers:{ready:true}}});
 const clock=app.clock!;
 clock.pause();
 const text=Array.from({length:1000},(_,i)=>"段落 "+i).join("\n\n");
 async function sample(){
   const start=app.host.posts().length;
   await app.host.send("frames",8);
   await clock.runFor(145);
   return app.host.posts().slice(start).map(post=>post.data as Frame);
 }
 try{
   await app.host.send("source",JSON.stringify({text,mode:"live"}));
   await clock.runFor(100);
   await app.host.send("baseline");
   let shift=0;
   for(const row of [100,500,900]){
     await app.host.send("focus",text.indexOf("段落 "+row+"\n")+shift++);
     await clock.runFor(320);
     const start=(await sample()).at(-1)!;
     await app.host.send("insert","字");
     const edit=await sample();
     await app.press("text:段落 "+(row+3));
     const switchRow=await sample();
     await app.host.send("geometry");
     const geometry=app.host.posts().at(-1)!.data as {splices:number;retained:number;replacements:number};
     console.log(JSON.stringify({row,start,edit,switchRow,geometry}));
     expect(geometry.splices>0&&geometry.retained>0).toBe(true);expect(geometry.replacements).toBe(0);
     expect([...edit,...switchRow].every(frame=>Math.abs(frame.y-start.y)<=1)).toBe(true);
   }
 }finally{app.dispose();}
},20000);

test("触摸拖动和放手后不争抢滚动",async()=>{
 const app=await open("./WindowWitness.tsx",{width:480,height:720,platform:"android",clock:{},host:{handlers:{ready:true}}});
 const clock=app.clock!;
 clock.pause();
 const text=Array.from({length:1000},(_,i)=>"段落 "+i).join("\n\n");
 try{
   await app.host.send("source",JSON.stringify({text,mode:"preview"}));
   await clock.runFor(100);
   for(const row of [100,500,900]){
     await app.host.send("focus",text.indexOf("段落 "+row+"\n"));
     await clock.runFor(160);
     const start=app.host.posts().length;
     await app.host.send("frames",36);
     await app.drag("id:markdown-preview",{y:-160},{hold:16});
     await clock.runFor(640);
     const drag=app.host.posts().slice(start).map(post=>post.data as Frame);
     console.log(JSON.stringify({row,drag}));
     expect(drag.length).toBe(36);
     expect(drag.at(-1)!.scroll>drag[0].scroll).toBe(true);
     for(let i=1;i<drag.length;i++)expect(drag[i].scroll+1>=drag[i-1].scroll&&drag[i].reason!=="anchor").toBe(true);
   }
 }finally{app.dispose();}
},20000);

test("原生滚动跨窗双向移交保住相同源行，不触发全量替换",async()=>{
 const app=await open("./WindowWitness.tsx",{width:860,height:680,platform:"windows",clock:{},host:{handlers:{ready:true}}});
 const clock=app.clock!;
 clock.pause();
 const lines=Array.from({length:1200},(_,i)=>"段落 "+i+"\n\n");
 const first=lines.slice(0,900).join(""),second=lines.slice(300).join(""),shift=lines.slice(0,300).join("").length;
 async function frame(){
   await app.host.send("frames",1);
   await clock.runFor(20);
   return app.host.posts().at(-1)!.data as Frame;
 }
 try{
   await app.host.send("source",JSON.stringify({text:first,mode:"preview"}));await clock.runFor(100);
   await app.host.send("focus",first.indexOf("段落 500\n"));await clock.runFor(120);
   await app.host.send("baseline");
   const initial=await frame();
   await app.host.send("source",JSON.stringify({text:second,start:shift}));
   const forward=await frame();
   await app.host.send("source",JSON.stringify({text:first,start:0}));
   const back=await frame();
   await app.host.send("geometry");
   const geometry=app.host.posts().at(-1)!.data as {splices:number;retained:number;replacements:number};
   console.log(JSON.stringify({initial,forward,back,geometry}));
   expect([forward.offset+shift,back.offset]).toEqual([initial.offset,initial.offset]);
   expect([forward.id,back.id]).toEqual([initial.id,initial.id]);
   expect([forward.y,back.y]).toEqual([initial.y,initial.y]);
   expect(geometry.splices>=4&&geometry.retained>0).toBe(true);
   expect(geometry.replacements).toBe(0);
 }finally{app.dispose();}
});
