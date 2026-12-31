import {expect,open,test} from "nsh/test";
import {BlockDirectory,streamedDirectory} from "./structure";
import {headingLevel,insertBlock,listFormat} from "./formatting";
import {documentHistory,snapshotSpan} from "./revisions";
import {documentText} from "./session";
import {livePreview,toggleTask} from "./live";
import {mapReadingAnchor,RowHeights} from "./scroll";

test("带标题的附件与内联和参考链接只按安全目标命中",()=>{
  const links=['[HarborGauge.csv](../attachments/2e/g.csv "rf-asset:27")','[海](<https://example.org/sea> "潮 (高)")',"[风](https://example.org/wind '标题')","[章](#notes 'test')","[岸][coast]","[坏](javascript:alert '标题')","[错](a b)"];
  const raw=links.join(" ")+'\n\n[coast]: <../notes/1.md> "海岸"';
  const result=livePreview(documentText(raw),new BlockDirectory(raw),{start:{line:0,column:0},end:{line:2,column:0}},[-1,-1],{fontSize:16,lineHeight:26,accent:"blue",muted:"gray",stone:"silver"});
  expect(result.hits.map(item=>item.link)).toEqual(["../attachments/2e/g.csv","https://example.org/sea","https://example.org/wind","#notes","../notes/1.md"]);
  for(const [index,hit] of result.hits.entries()){
    expect(raw.slice(hit.from,hit.to)).toBe(links[index]);
    expect(result.decorations.some(mark=>mark.label===""&&mark.range.start.column===raw.indexOf("]",hit.from)&&mark.range.end.column===hit.to)).toBe(true);
  }
});

test("点击任务后保留勾选框，键盘进入标记可改原文",()=>{
  const raw="\uFEFF标题\r\n- [ ] 风速";
  function render(body:string,caret:number){
    const view=documentText(body);
    return livePreview(view,new BlockDirectory(body),{start:{line:0,column:0},end:{line:1,column:8}},[1,1,view.position(caret).column],{fontSize:16,lineHeight:26,accent:"blue",muted:"gray",stone:"silver"});
  }
  const start=render(raw,raw.length);
  expect(start.decorations.some(item=>item.label==="☐")).toBe(true);
  const change=toggleTask(raw,start.hits[0].task!)!;
  expect(change.source).toBe(raw.replace("[ ]","[x]"));
  expect(change.selection.head).toBe(raw.indexOf("风速"));
  const checked=render(change.source,change.selection.head);
  expect(checked.decorations.some(item=>item.label==="☑")).toBe(true);
  expect(toggleTask(change.source,checked.hits[0].task!)?.source).toBe(raw);
  expect(render(change.source,change.source.indexOf("x")).decorations.some(item=>item.label==="☑")).toBe(false);
});

test("小表格不计分隔行，图片按缩略尺寸预留",()=>{
  const raw='| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n\n<img src="sea.png" width="240" height="60">';
  const result=livePreview(documentText(raw),new BlockDirectory(raw),{start:{line:0,column:0},end:{line:5,column:0}},[-1,-1],{fontSize:16,lineHeight:26,accent:"blue",muted:"gray",stone:"silver"});
  expect(result.blocks[0].height<=125).toBe(true);
  expect(result.blocks[1].height<=90).toBe(true);
});

function edit(line:number,column:number,endLine:number,endColumn:number,text:string){
  return {range:{start:{line,column},end:{line:endLine,column:endColumn}},text};
}

test("原文与显示偏移互逆，未改换行和组合字符逐字保留",()=>{
  const raw="\uFEFF甲\r\n乙\r👩‍💻e\u0301\n丙\r\n";
  const view=documentText(raw);
  expect(view.value).toBe("甲\n乙\n👩‍💻e\u0301\n丙\n");
  expect(view.edited({value:view.value,edits:[]})?.source).toBe(raw);
  for(let i=0;i<=view.value.length;i++){
    const offset=view.original(i);
    expect(view.offset(view.position(offset))).toBe(offset);
  }
  expect(view.edited({value:view.value.replace("乙","乙丙"),edits:[edit(1,1,1,1,"丙")]})?.source).toBe(raw.replace("乙","乙丙"));
  expect(view.edited({value:"首\n"+view.value,edits:[edit(0,0,0,0,"首\n")]})?.source).toBe("\uFEFF首\r\n"+raw.slice(1));
  expect(view.edited({value:"",edits:[edit(0,0,4,0,"")]})?.source).toBe("\uFEFF");
  expect(view.edited({value:view.value.slice(0,-1),edits:[edit(3,1,4,0,"")]})?.source).toBe(raw.slice(0,-2));
  expect(documentText(raw,1).value[0]).toBe("\uFEFF");
});

test("跨段粘贴和多光标保留中段、换行与单次事务",()=>{
  const middle="中\r\n间\r👩‍💻e\u0301\n";
  const raw="\uFEFF甲\r\n乙\r"+middle+"🌊原";
  const view=documentText(raw);
  const value="前\n两\n"+middle.replace(/\r\n?/g,"\n")+"🌊末尾";
  const edits=[edit(5,2,5,3,"末尾"),edit(0,0,2,0,"前\n两\n")];
  const result=view.edited({value,edits})!;
  expect(result.source).toBe("\uFEFF前\r\n两\r"+middle+"🌊末尾");
  expect(documentText(result.source).value).toBe(value);
  const history=documentHistory();
  history.record(result.edits,21);
  expect(history.move(result.source,false,21)?.source).toBe(raw);
  expect(history.move(raw,false,21)).toBeUndefined();
  expect(history.move(raw,true,21)?.source).toBe(result.source);
  expect(view.edited({value,edits:edits.reverse()})).toBeUndefined();
  expect(view.edited({value:"",edits:[]})).toBeUndefined();
  expect(view.edited({value:view.value,edits:[edit(0,2,0,2,"")]})).toBeUndefined();
  expect(view.edited({value:view.value,edits:[edit(5,1,5,1,"")]})).toBeUndefined();
  expect(view.edited({value:value+"!",edits:edits.reverse()})).toBeUndefined();
});

test("原始快照仅用于保存和外部换版，工具栏保住 BOM 与混合行尾",()=>{
  const raw="\uFEFF甲\r乙\r\n丙",selection={anchor:3,head:4};
  const batch=headingLevel(raw,selection,1)!;
  expect(batch.source).toBe("\uFEFF甲\r# 乙\r\n丙");
  expect(insertBlock(raw,selection,"---")?.source).toBe("\uFEFF甲\r乙\r\n\r\n---\r\n\r\n\r\n丙");
  const lists=listFormat(raw,{anchor:1,head:raw.length},"bullet")!;
  expect(lists.source).toBe("\uFEFF- 甲\r- 乙\r\n- 丙");
  const history=documentHistory();
  history.record(lists.edits);
  expect(history.move(lists.source,false)?.source).toBe(raw);
  expect(snapshotSpan(raw+"🌊",raw+"🌿")).toEqual({from:raw.length,removed:"🌊",inserted:"🌿"});
});

test("一万处替换只提交一次并可逆",()=>{
  const raw="甲\n".repeat(10000),value="乙🌊\n".repeat(10000);
  const edits=Array.from({length:10000},(_,i)=>edit(9999-i,0,9999-i,1,"乙🌊"));
  const result=documentText(raw).edited({value,edits})!;
  expect(result.source===value).toBe(true);
  const history=documentHistory();
  history.record(result.edits);
  expect(history.move(value,false)?.source===raw).toBe(true);
  expect(history.canUndo()).toBe(false);
  expect(history.move(raw,true)?.source===value).toBe(true);
});

test("可见行装饰与命中使用原文坐标，排除围栏与隐藏行",()=>{
  const raw="# 标题\n\n**甲** *乙* ~~丙~~ "+String.fromCharCode(96)+"x"+String.fromCharCode(96)+" [[海|浪]] [网址](https://example.org)\n\n- [x] 完成\n\n~~~\n- [ ] 围栏\n~~~\n\n![图](sea.png)\n\n|表|\n|-|\n|值|\n\n"+"无".repeat(500000);
  const view=documentText(raw),catalog=new BlockDirectory(raw);
  const render=(line:number)=>livePreview(view,catalog,{start:{line:0,column:0},end:{line:16,column:10}},[line,line],{fontSize:16,lineHeight:26,accent:"blue",muted:"gray",stone:"silver"});
  const result=render(-1);
  for(const token of ["bold","italic","operator"])expect(render(2).decorations.some(item=>item.token===token)).toBe(true);
  expect(result.blocks.length).toBe(2);
  expect(result.hits.map(item=>item.task??item.link)).toEqual(["海","https://example.org",raw.indexOf("[x]")+1]);
  expect(result.decorations.filter(item=>item.label==="").length>=10).toBe(true);
  expect(result.decorations.find(item=>item.fontFamily==="monospace")?.range.start.line).toBe(2);
  expect(render(0).decorations.some(item=>item.range.start.line===0&&item.label==="")).toBe(false);
  expect(render(2).decorations.some(item=>item.range.start.line===2&&item.label!==undefined)).toBe(false);
});

test("更换文档与四模式复用同一会话，撤销不穿透文档",async()=>{
  const app=await open("../MarkdownWitness.tsx",{platform:"windows",host:{handlers:{}}});
  try{
    for(const [body,mode] of [["首稿","live"],["新稿","source"],["末稿","split"]]){
      await app.host.send("document",JSON.stringify({body,mode}));
      await app.wait(50);
      await app.host.send("focus","2");
      await app.wait(45);
      await app.keyboard.press("mod+z");
      await app.host.send("snapshot","");
      expect(app.texts().includes("2|"+body)).toBe(true);
      await app.host.send("insert","文");
      await app.host.send("selection","");
      expect(app.texts().includes("1|3|3|false")).toBe(true);
    }
    await app.press("id:set-preview");await app.press("id:set-live");
    await app.host.send("selection","");
    expect(app.texts().includes("1|3|3|false")).toBe(true);
  }finally{app.dispose();}
});

test("五种规模单轴跨屏选择，删除与撤销重做精确还原",async()=>{
  const app=await open("../MarkdownWitness.tsx",{width:880,height:740,platform:"windows",host:{handlers:{}}});
  try{
    const mixed="\uFEFF# 标题\r\n\r\n👩‍💻e\u0301\r~~~\n[[海]]\r\n~~~\n\n|表|\n|-|\n|潮|\r\n\n![图](sea.png)\n";
    for(const body of ["文".repeat(500),"潮汐\n\n".repeat(25000),"潮汐".repeat(250000),("风平浪静".repeat(24)+"海岸\n\n").repeat(10000),mixed]){
      await app.host.send("document",JSON.stringify({body,mode:"live",embedded:true}));
      await app.wait(80);
      await app.host.send("focus","1");await app.wait(55);
      await app.keyboard.press("mod+a");await app.host.send("selection","");
      expect(app.texts().includes("1|"+Number(body.startsWith("\uFEFF"))+"|"+body.length+"|false")).toBe(true);
      await app.keyboard.press("mod+c");
      expect(app.clipboard()===documentText(body).value).toBe(true);
      await app.keyboard.press("backspace");
      const check=async(expected:string)=>{
        await app.host.send("exact",expected);
        expect(app.texts().includes("exact")).toBe(true);
      };
      const empty=body.startsWith("\uFEFF")?"\uFEFF":"";
      await check(empty);await app.keyboard.press("mod+z");await check(body);
      await app.keyboard.press("mod+y");await check(empty);
      await app.keyboard.press("mod+shift+z");await check(empty);
      console.log(JSON.stringify({units:body.length,restored:true,copy:app.clipboard()?.length}));
    }
  }finally{app.dispose();}
},45000);

test("编辑态单轴三处滚轮逐帧单调，不回拉到旧光标",async()=>{
  const app=await open("./WindowWitness.tsx",{width:880,height:740,platform:"windows",clock:{},host:{handlers:{ready:true}}});
  const clock=app.clock!;
  clock.pause();
  try{
    for(const text of ["潮汐".repeat(250000),("风平浪静".repeat(24)+"海岸\n\n").repeat(10000)]){
      await app.host.send("source",JSON.stringify({text,mode:"live",identity:text.length}));
      await clock.runFor(160);
      for(const fraction of [.1,.5,.9]){
        await app.host.send("focus",text.length*fraction);await clock.runFor(120);
        const start=app.host.posts().length;
        await app.host.send("frames",30);
        for(let i=0;i<10;i++){
          await app.wheel("id:markdown-input",{y:32});await clock.runFor(40);
        }
        await clock.runFor(180);
        const trace=app.host.posts().slice(start).map(post=>(post.data as Frame).scroll);
        const reverse=Math.max(0,...trace.slice(1).map((value,index)=>trace[index]-value));
        console.log(JSON.stringify({units:text.length,fraction,trace,reverse}));
        expect(trace.length).toBe(30);
        expect(trace.at(-1)!>trace[0]&&reverse<=1).toBe(true);
      }
    }
  }finally{app.dispose();}
},30000);

test("目录与切片按真实连续差更新，测高随内容或布局失效",()=>{
 const body=Array.from({length:1000},(_,i)=>"段落"+i).join("\n\n"),catalog=new BlockDirectory(body);
 const next=new BlockDirectory(body+"\n\n尾",catalog,{from:body.length,removed:"",inserted:"\n\n尾"});
 expect(next.spliceFrom(catalog)).toEqual([1000,0,1]);
 expect(catalog.range(100,200).spliceFrom(catalog.range(100,200))).toEqual([0,0,0]);
 expect(catalog.range(0,100).spliceFrom(catalog.range(0,101))).toEqual([100,1,0]);
 expect(catalog.range(80,200).spliceFrom(catalog.range(100,200))).toEqual([0,0,20]);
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
 undo.record([{from:1,removed:"",inserted:"新"}],10);
 expect(undo.move("一新",false,14)).toBeUndefined();
 expect(undo.move("标题一新",false,8)?.source).toBe("标题一");
});

test("超长表格、标题和围栏保留语义块，保留跨窗定义",()=>{
 const source="# "+"长".repeat(10000)+"\n\n|A|B|\n|---|---|\n"+"|中|🌊|\n".repeat(8000)+"\n~~~ts\n"+"🦉".repeat(20000)+"\n~~~";
 const catalog=new BlockDirectory(source);
 for(let index=0;index<catalog.length;index++){
   const row=catalog.at(index);
   expect(row.source).toBe(source.slice(row.from,row.to));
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

test("巨段按实测正文高度定位，冷跳末段不扩张滚动范围",async()=>{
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

test("巨段跨越旧切点保持同一个输入面及顶距",async()=>{
 const app=await open("./WindowWitness.tsx",{width:440,height:820,platform:"web",host:{handlers:{ready:true}}});
 try{
   await app.host.send("source",JSON.stringify({text:"潮汐".repeat(8200),mode:"live"}));
   for(const offset of [0,4096,8192,0]){
     await app.host.send("focus",offset);
     await app.wait(160);
     const body=app.layout("id:markdown-body")!,input=app.layout("id:markdown-input")!;
     expect(input.clipped||input.hidden).toBe(false);
     const pending=app.layoutTree(),surfaces=[],axes=[];
     while(pending.length){
       const node=pending.pop()!;
       if(node.testID==="markdown-input")surfaces.push(node);
       if(node.type==="scroll"||node.type==="list")axes.push(node);
       pending.push(...node.children);
     }
     expect(surfaces.length).toBe(1);
     expect(axes.length).toBe(1);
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

test("整篇编辑不挂列表，切换光标不改滚动位置",async()=>{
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
     expect(geometry.splices).toBe(0);expect(geometry.replacements).toBe(0);
     expect([...edit,...switchRow].every(frame=>Math.abs(frame.scroll-start.scroll)<=1)).toBe(true);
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
