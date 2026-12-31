import {test,expect,open} from "nsh/test";
import {fileIntent} from "./FileInput";
import {codePoints} from "./markdown/revisions";
import {markdownIndex} from "./adapters";
import {planTextMerge,resolveTextMerge} from "./markdown/merge";
import {BlockDirectory,markdownBlocks,markdownHeadings} from "./markdown/structure";
import {toggleFormat,listFormat,quoteFormat,headingLevel,insertBlock,link} from "./markdown/formatting";
import {chooseWiki,wikiQuery} from "./markdown/completion";
import {changeTable,markdownTables,tableCellAt,tableCells} from "./markdown/tables";
import {linkedMarkdown} from "./markdown/preview";
import {lineForOffset,offsetForLine} from "./markdown/scroll";
import {imageDimension,formatImage,imageSpans,trackImages} from "./markdown/image-format";

test("拖放在松手时核对修饰键和写入权限",()=>{
 const keys={control:false,shift:false,alt:false,altGraph:false,platform:false};
 expect(fileIntent(true,keys)).toBe("copy");
 expect(fileIntent(true,{...keys,control:true})).toBe("copy");
 expect(fileIntent(true,{...keys,shift:true})).toBe("move");
 expect(fileIntent(true,{...keys,control:true,shift:true})).toBe("link");
 expect(fileIntent(true,{...keys,alt:true})).toBe("link");
 expect(fileIntent(false,{...keys,control:true})).toBe("blocked");
});

test("原生图片剪贴板与文件拖入均受编辑权限约束",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:1000,height:720,platform:"windows",host:{handlers:{}}});
 try{
  const png="iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
  await app.host.send("picture","data:image/png;base64,"+png);
  await app.waitFor("text:copied");
  await app.press("label:插入");
  await app.press("label:粘贴图片");
  await app.waitFor("text:image/png-68");
  await app.host.send("readOnly",true);
  await app.dropFiles("id:markdown-input",["file:///sample.png"]);
  expect(app.shows("text:image/png-68")).toBe(true);
  await app.host.send("readOnly",false);
  await app.dropFiles("id:markdown-input",["file:///sample.png"]);
  await app.waitFor("text:pick");
 }finally{app.dispose();}
});

test("UTF-16 格式选区、标题和离线双链补全",()=>{
 const before="🌊中";expect(toggleFormat(before,{anchor:2,head:3},"bold").source).toBe("🌊**中**");
 const rich="# 一\n\n正文\n\n## 二\n\n末段";expect(markdownHeadings(rich).map(part=>part.text)).toEqual(["一","二"]);
 expect(markdownBlocks(rich).map(part=>rich.slice(part.from,part.to))).toEqual(["# 一","正文","## 二","末段"]);
 expect(wikiQuery("找 [[提",5)?.query).toBe("提");expect(chooseWiki("找 [[提]]",5,"工程/目标","注")?.source).toBe("找 [[工程/目标|注]]");
 expect(chooseWiki("[[",2,"../outside")).toBeUndefined();
 expect(linkedMarkdown("正文 [[路径|连结]]\n\n```\n[[代码]]\n```").anchors).toEqual(["路径"]);
});
test("原生表格行列、对齐、转义与图片尺寸边界",()=>{
 const source="| A | B |\n| --- | :---: |\n| x | y |";const parsed=markdownTables(source);expect(parsed.length).toBe(1);
 expect(parsed[0].align).toEqual(["none","center"]);expect(tableCells("| x\\|y | z |")).toEqual(["x\\|y","z"]);
 expect(changeTable(source,0,1,0,"cell","a|b")?.source.includes("a\\|b")).toBe(true);
 expect(changeTable(source,0,0,0,"row-delete")).toBeUndefined();
 const wider=changeTable(source,0,1,0,"column-after")!;expect(markdownTables(wider.source)[0].align.length).toBe(3);
 expect(imageDimension("32769")).toBeUndefined();expect(imageDimension("320")).toBe(320);
 expect(formatImage({src:"a.png",alt:"图",title:""})).toBe('<img src="a.png" alt="图">');
 const aligned=formatImage({src:"asset.png",alt:"中文",title:"",width:160,height:80,align:"right"});
 const sourceWithImage="前文 ![图](assets/local.png)\n\n"+aligned;
 const spans=imageSpans(sourceWithImage);
 expect(spans.map(span=>span.src)).toEqual(["assets/local.png","asset.png"]);
 expect(spans[1].align).toBe("right");
 expect(sourceWithImage.slice(spans[1].from,spans[1].to)).toBe(aligned);
 expect(trackImages(sourceWithImage).source.includes("reeflat-image:1")).toBe(true);
 expect(imageSpans('<img src="asset.png" width="90000">').length).toBe(0);
});
test("段落菜单套用冻结标题、引用、任务列表与链接选区",()=>{
 const body="> - 一\n> - 二";
 const full={anchor:0,head:body.length};
 expect(listFormat(body,full,"ordered")?.source).toBe("> 1. 一\n> 2. 二");
 expect(quoteFormat(body,full)?.source).toBe("- 一\n- 二");
 expect(headingLevel(body,full,2)?.source).toBe("> - ## 一\n> - ## 二");
 const address=link("文档",{anchor:0,head:2},"");
 expect(address.source).toBe("[文档](https://)");
 expect(address.source.slice(address.selection.anchor,address.selection.head)).toBe("https://");
 expect(insertBlock("文字",{anchor:2,head:2},"---")?.source).toBe("文字\n\n---\n\n");
 const table="| A | B |\n| --- | --- |\n| x\\|y | z |";
 expect(tableCellAt(table,table.lastIndexOf("y"))).toEqual({from:0,row:1,column:0});
 expect(tableCellAt(table,table.lastIndexOf("z"))).toEqual({from:0,row:1,column:1});
});
test("独立修改自动并入、冲突未选禁止保存、双方都保留不重复公共行",()=>{
 const clean=planTextMerge("a\nb\nc\n","A\nb\nc\n","a\nb\nC\n");expect(resolveTextMerge(clean)).toBe("A\nb\nC\n");
 const conflict=planTextMerge("旧","本机","远端");expect(resolveTextMerge(conflict)).toBe(null);
 expect(resolveTextMerge(conflict,["both"])).toBe("本机\n远端");expect(resolveTextMerge(conflict,["remote"])).toBe("远端");
});
test("冻结双栏块级映射对同一位置双向、封顶且保留接续块",()=>{
 const ranges=[{from:0,to:18,top:0,height:48},{from:20,to:32,top:48,height:60},{from:34,to:46,top:108,height:20}];
 expect(offsetForLine(ranges,26)).toBe(78);
 expect(lineForOffset(ranges,78)).toBe(26);
 expect(offsetForLine(ranges,41)?.toFixed(5)).toBe("119.66667");
 expect(offsetForLine(ranges,-1)).toBe(0);
 expect(lineForOffset(ranges,180)).toBe(46);
});

test("原位编辑表体、同长替换与撤销即时刷新预览",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:840,height:720,platform:"windows",host:{handlers:{}}});
 try{
  const header="| 站点 | 水深 |\n| --- | --- |\n| ";
  const body=header+" | 12 米 |"+"\n| 东岸 | 8 米 |".repeat(13);
  await app.host.send("document",JSON.stringify({body,mode:"live"}));
  await app.host.send("focus",header.length);
  await app.waitFor("text:12 米");
  await app.type("id:markdown-input","北岸");
  await app.waitUntil(()=>app.texts().includes("北岸"));
  await app.keyboard.press("left");
  await app.keyboard.press("shift+left");
  await app.type("id:markdown-input","南");
  await app.waitUntil(()=>app.texts().includes("南岸"));
  expect(app.texts().includes("北岸")).toBe(false);
  await app.keyboard.press("mod+z");
  await app.waitUntil(()=>app.texts().includes("北岸"));
  expect(app.texts().includes("南岸")).toBe(false);
  await app.host.send("selection","");
  expect(app.texts().some(value=>value.startsWith("1|"))).toBe(true);
 }finally{app.dispose();}
});

test("原位修改同尺寸图片地址即时刷新预览",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:840,height:720,platform:"windows",host:{handlers:{}}});
 try{
  const body='<img src="a.png" width="160" height="18">';
  await app.host.send("document",JSON.stringify({body,mode:"live"}));
  await app.waitFor("text:image:a.png:160");
  await app.host.send("focus",body.indexOf("a.png"));
  await app.keyboard.press("shift+right");
  await app.type("id:markdown-input","b");
  await app.waitFor("text:image:b.png:160");
  expect(app.texts().includes("image:a.png:160")).toBe(false);
  await app.keyboard.press("mod+z");
  await app.waitFor("text:image:a.png:160");
  expect(app.texts().includes("image:b.png:160")).toBe(false);
 }finally{app.dispose();}
});

test("原生唯一 Editor 四模式和 MergeReview 冲突选项",async()=>{
 const app=await open("./MarkdownWitness.tsx",{host:{handlers:{}}});
 try{
  for(const mode of ["source","preview","split","live"]){await app.press("id:set-"+mode);expect(app.texts().includes("merge")).toBe(true);}
  await app.press("id:set-preview");expect(app.texts().includes("image:asset.png:160")).toBe(true);
  await app.press("id:merge");expect(app.texts().includes("本机")).toBe(true);expect(app.texts().includes("远端")).toBe(true);
 }finally{app.dispose();}
});

for(const [scenario,expected] of [["lateDeletion","true|true|Ax词|true"],["lateCreation","true|1|本地|外部|true"]]){
 test("笔记在途回包不锁死候选或推进未展示的父版 "+scenario,async()=>{
  let allocated=33;
  const app=await open("./NoteEditorWitness.tsx",{platform:"windows",host:{handlers:{command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-"+String(++allocated).padStart(12,"0")})}}});
  try{
   await app.waitFor("text:opened");await app.host.send(scenario,"");
   await app.waitUntil(()=>app.texts().some(value=>value.includes("|")));
   expect(app.texts().find(value=>value.includes("|"))).toBe(expected);
  }finally{app.dispose();}
 });
}

test("聚焦后外部换版，继续键入不能以未显示的父版提交",async()=>{
 for(const external of ["B","A"]){
  const app=await open("./NoteEditorWitness.tsx",{platform:"windows",host:{handlers:{command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-000000000011"})}}});
  try{
   await app.waitFor("text:opened");await app.host.send("focus","");await app.keyboard.press("end");
   await app.host.send("external",external);await app.waitFor("text:read 2");
   await app.setColorScheme("dark");await app.setColorScheme("light");
   expect(app.texts().includes("A")).toBe(true);await app.type("label:正文","x");await app.host.send("save","");
   await app.waitUntil(()=>app.texts().some(value=>value.includes("|")));
   expect(app.texts().find(value=>value.includes("|"))).toBe(external==="B"?"false|true|0|Second|B|Ax":"true|false|2|Second|Ax|Ax");
  }finally{app.dispose();}
 }
});

test("实时段落软换行与删除复用同一视口",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:316,height:720,platform:"windows",host:{handlers:{}}});
 function height(){
  const pending=app.layoutTree();
  while(pending.length){
   const node=pending.pop()!;
   if(node.testID==="markdown-input")return node.frame.height;
   pending.push(...node.children);
  }
  return 0;
 }
 try{
  await app.host.send("document",JSON.stringify({body:"a",mode:"live",embedded:true}));
  await app.host.send("focus","1");await app.waitFor("id:markdown-input");
  const single=height();
  await app.type("id:markdown-input","长链接测试".repeat(30));
  await app.wait(64);
  expect(single>0&&height()===single).toBe(true);
  await app.host.send("snapshot","");expect(app.texts().some(value=>value.startsWith("151|"))).toBe(true);
  await app.keyboard.press("mod+a");await app.keyboard.press("backspace");
  await app.wait(64);expect(height()).toBe(single);
 }finally{app.dispose();}
});

test("增量目录在重复段落、围栏和跨页语法变化后与完整扫描一致",()=>{
 const body="一\n\n一\n\n".repeat(250)+"# 末尾\n\n[注]: https://example.org";
 const initial=new BlockDirectory(body);
 for(const inserted of ["新增\n\n","x","~~~\n","~~~\n# 代码\n~~~\n","- 项目\n\n  继续\n\n","|h|\n|---|\n|x|\n\n"]){
  const at=3*260,next=body.slice(0,at)+inserted+body.slice(at);
  const catalog=new BlockDirectory(next,initial,{from:at,removed:"",inserted});
  const rows=Array.from({length:catalog.length},(_,index)=>catalog.at(index));
  const key=(row:typeof rows[number])=>[row.from,row.to,row.kind,row.source];
  expect(rows.map(key)).toEqual(markdownBlocks(next).map(key));
  expect(new Set(rows.map(row=>row.id)).size).toBe(rows.length);
  expect(catalog.at(0).id).toBe(initial.at(0).id);
  if(inserted!=="~~~\n")expect(rows.at(-1)!.id).toBe(initial.at(initial.length-1).id);
 }
 const text="🌊\n\n中\n😀\n",index=markdownIndex(text);
 for(let at=0;at<=text.length;at++)expect(index.offset(index.position(at))).toBe(at);
 expect(codePoints(text)).toBe(Array.from(text).length);
});

test("同文档 A 与 B 跨段编辑，跨分栏撤销与重做绝不串段",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:960,height:720,platform:"windows",host:{handlers:{}}});
 async function snapshot(value:string){
  await app.host.send("snapshot","");
  expect(app.texts().find(text=>text.includes("|"))).toBe(value.length+"|"+value);
 }
 try{
  await app.host.send("document",JSON.stringify({body:"A\n\nB",mode:"live",embedded:true}));
  await app.host.send("focus","1");await app.keyboard.press("end");await app.type("id:markdown-input","x");
  await snapshot("Ax\n\nB");
  await app.host.send("focus","5");await app.keyboard.press("end");await app.type("id:markdown-input","y");
  await snapshot("Ax\n\nBy");
  await app.keyboard.press("mod+z");await snapshot("Ax\n\nB");
  await app.keyboard.press("mod+shift+z");await snapshot("Ax\n\nBy");
  await app.press("id:set-split");await app.host.send("focus","6");
  await app.keyboard.press("mod+z");await snapshot("Ax\n\nB");
  await app.press("id:set-live");await app.host.send("focus","5");
  await app.keyboard.press("mod+z");await snapshot("A\n\nB");
  await app.keyboard.press("mod+y");await snapshot("Ax\n\nB");
  await app.keyboard.press("mod+y");await snapshot("Ax\n\nBy");
 }finally{app.dispose();}
});

test("直接调用共享编辑器遇外部换版保留两份，不提交错版",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:960,height:720,platform:"windows",host:{handlers:{}}});
 try{
  await app.host.send("document",JSON.stringify({body:"A",mode:"source"}));
  await app.host.send("focus","1");await app.keyboard.press("end");
  await app.host.send("external","B");await app.type("id:markdown-input","x");
  await app.host.send("snapshot","");
  expect(app.texts().includes("1|B")).toBe(true);
  expect(app.texts().includes("Ax")).toBe(true);
  expect(app.texts().includes("B")).toBe(true);
 }finally{app.dispose();}
});

test("长文边界、密集标题、单巨段和长围栏在单一输入面保留尾段并可编辑",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:960,height:720,platform:"windows",host:{handlers:{}}});
 try{
  for(const length of [65535,65536,65537,100000,500000]){
   const body="# 标题\n\n一段普通的中文内容和 [[双链]]。\n\n";
   await app.host.send("document",JSON.stringify({body,length,mode:"preview",embedded:true}));
   await app.host.send("focus",String(length-1));await app.wait(64);
   expect(app.texts().some(text=>text.includes("尾部END"))).toBe(true);
   expect(JSON.stringify(app.layoutTree()).length<300000).toBe(true);
   await app.press("id:set-live");await app.host.send("focus",String(length));
   await app.host.send("insert","x");await app.host.send("snapshot","");
   expect(app.texts().some(text=>text.startsWith((length+1)+"|")&&text.endsWith("尾部ENDx"))).toBe(true);
  }
  for(const body of ["海","~~~ts\n"+"代码\n".repeat(166665)]){
   await app.host.send("document",JSON.stringify({body,length:500000,mode:"live",embedded:true}));
   await app.host.send("focus","500000");await app.host.send("insert","x");await app.host.send("snapshot","");
   expect(app.texts().some(text=>text.startsWith("500001|")&&text.endsWith("尾部ENDx"))).toBe(true);
  }
 }finally{app.dispose();}
},30000);

test("长文切换外观保留编辑器实例、尾段选区、位置与撤销重做",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:780,height:640,platform:"windows",host:{handlers:{}}});
 async function selection(){
  await app.host.send("selection","");
  return app.texts().find(value=>value.endsWith("|false"));
 }
 try{
  await app.host.send("document",JSON.stringify({body:"前文段落\n\n",length:100000,mode:"live",embedded:true}));
  await app.host.send("focus","100000");await app.wait(96);
  await app.host.send("insert","x");await app.wait(96);
  const before=await selection(),anchor=app.layout("id:markdown-input")!;
  expect(before?.endsWith("|100001|100001|false")).toBe(true);
  for(const mode of ["dark","light"] as const){
   await app.setColorScheme(mode);await app.wait(64);
   expect(await selection()).toBe(before);
   expect(app.layout("id:markdown-input")!.y).toBe(anchor.y);
  }
  await app.keyboard.press("mod+z");await app.host.send("snapshot","");
  expect(app.texts().some(value=>value.startsWith("100000|")&&value.endsWith("尾部END"))).toBe(true);
  await app.keyboard.press("mod+shift+z");await app.host.send("snapshot","");
  expect(app.texts().some(value=>value.startsWith("100001|")&&value.endsWith("尾部ENDx"))).toBe(true);
 }finally{app.dispose();}
},15000);

test("组合输入期间不发布候选，不接受外部替换或模式切换",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:890,height:640,platform:"windows",host:{handlers:{}}});
 try{
  await app.host.send("document",JSON.stringify({body:"原",mode:"source"}));
  await app.host.send("focus","1");
  await app.compose("id:markdown-input","pin");
  await app.setColorScheme("dark");
  await app.host.send("snapshot","");expect(app.texts().includes("1|原")).toBe(true);
  await app.host.send("external","另");
  await app.compose("id:markdown-input","");
  await app.type("id:markdown-input","拼");
  await app.host.send("snapshot","");expect(app.texts().includes("1|另")).toBe(true);
  expect(app.texts().some(value=>value.includes("拼"))).toBe(true);
 }finally{app.dispose();}
});

test("分栏长文的最后一段与第一个标题可双向定位",async()=>{
 const app=await open("./MarkdownWitness.tsx",{width:1060,height:760,platform:"windows",host:{handlers:{}}});
 try{
  await app.host.send("document",JSON.stringify({body:"# 长文标题\n\n"+"正文".repeat(28)+"\n\n",length:500000,mode:"split"}));
  await app.host.send("focus","500000");await app.wait(100);
  await app.host.send("insert","x");await app.host.send("snapshot","");
  expect(app.texts().some(value=>value.startsWith("500001|")&&value.endsWith("尾部ENDx"))).toBe(true);
  await app.host.send("focus","0");await app.wait(100);
  expect(app.texts().includes("长文标题")).toBe(true);
 }finally{app.dispose();}
},20000);

test("保存确认带回外部改动时，下一键仍以所见正文为准",async()=>{
 const app=await open("./NoteEditorWitness.tsx",{platform:"windows",host:{params:{multiline:true},handlers:{command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-000000000012"})}}});
 try{
  await app.waitFor("text:opened");await app.host.send("focus","1");await app.keyboard.press("end");
  await app.type("id:markdown-input","x");
  await app.host.send("parallel","");
  await app.host.send("save","");await app.waitUntil(()=>app.texts().some(value=>value.includes("|")));
  const first=app.texts().find(value=>value.includes("|"))!;
  expect(first.includes("true|false|2|First|Ax\n=\nB|Ax\n=\nZ")).toBe(true);
  await app.type("id:markdown-input","y");await app.host.send("save","");
  await app.waitUntil(()=>app.texts().some(value=>value.includes("|")&&value!==first));
  expect(app.texts().find(value=>value.includes("|"))?.includes("|First|Ax\n=\nB|Axy\n=\nZ")).toBe(true);
 }finally{app.dispose();}
});

test("巨段窗口增删与页首插入保留全部字符与唯一身份",()=>{
 for(const delta of ["x",""]){
  const before="甲".repeat(13000),after=before.slice(0,4095)+delta+before.slice(delta?4095:4096);
  const rows=new BlockDirectory(after,new BlockDirectory(before),{from:4095,removed:delta?"":"甲",inserted:delta});
  expect(rows.length).toBe(1);
  expect(rows.at(0).source===after).toBe(true);
 }
 const old=new BlockDirectory("A\n\nB"),next=new BlockDirectory("X\n\nA\n\nB",old,{from:0,removed:"",inserted:"X\n\n"});
 expect(next.at(0).id===next.at(1).id).toBe(false);
 expect(next.at(1).id).toBe(old.at(0).id);
});

test("删除时收齐组合词，另存遇存储拒绝保稿，按同一新身份原文分片重试",async()=>{
 let allocated=1000;
 const app=await open("./NoteEditorWitness.tsx",{platform:"windows",host:{handlers:{command:(packet:unknown)=>JSON.stringify({ok:true,id:JSON.parse(String(packet)).id,result:"01000000-0000-7000-8000-"+String(++allocated).padStart(12,"0")})}}});
 try{
  await app.waitFor("text:opened");await app.host.send("recover","");
  await app.waitUntil(()=>app.texts().some(value=>value.includes("|")));
  expect(app.texts().find(value=>value.includes("|"))).toBe("true|2|true|true|true|false");
 }finally{app.dispose();}
});

test("跨块引用按需采纳，长文内代码、图片、表格与嵌套大纲各自独立",()=>{
 const source="# 一\n\n## 二\n\n[读][书]和脚注[^海]\n\n"+"正文\n\n".repeat(18000)+"[书]: note.md\n\n[^海]: 解释\n\n|甲|乙|\n|---|---|\n|丙|丁|\n\n# 三";
 const directory=new BlockDirectory(source);
 expect(directory.references("[读][书]和脚注[^海]")).toBe("[书]: note.md\n\n[^海]: 解释");
 expect(directory.references("不相关")).toBe("");
 expect(directory.headings().map(item=>[item.text,item.children,item.to])).toEqual([["一",true,source.lastIndexOf("# 三")],["二",false,source.lastIndexOf("# 三")],["三",false,source.length]]);
 expect(directory.at(directory.length-2).kind).toBe("table");
 const mixed="`[[隐藏]] ![图](wrong.png)` [[甲]] ![图](a.png)";
 expect(linkedMarkdown(mixed).anchors).toEqual(["甲"]);
 expect(imageSpans(mixed).map(image=>image.src)).toEqual(["a.png"]);
});
