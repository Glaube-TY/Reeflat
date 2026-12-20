import {test,expect,open} from "nsh/test";
import {planTextMerge,resolveTextMerge} from "./markdown/merge";
import {markdownBlocks,markdownHeadings} from "./markdown/structure";
import {toggleFormat,listFormat,quoteFormat,headingLevel,insertBlock,link} from "./markdown/formatting";
import {chooseWiki,wikiQuery} from "./markdown/completion";
import {changeTable,markdownTables,tableCellAt,tableCells} from "./markdown/tables";
import {linkedMarkdown} from "./markdown/preview";
import {lineForOffset,offsetForLine} from "./markdown/scroll";
import {imageDimension,formatImage,imageSpans,trackImages} from "./markdown/image-format";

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

test("原生唯一 Editor 四模式和 MergeReview 冲突选项",async()=>{
 const app=await open("./MarkdownWitness.tsx",{host:{handlers:{}}});
 try{
  for(const mode of ["source","preview","split","live"]){await app.press("id:set-"+mode);expect(app.texts().includes("merge")).toBe(true);}
  await app.press("id:set-preview");expect(app.texts().includes("image:asset.png:160")).toBe(true);
  await app.press("id:merge");expect(app.texts().includes("本机")).toBe(true);expect(app.texts().includes("远端")).toBe(true);
 }finally{app.dispose();}
});
