import {test,expect} from "nsh/test";
import {sortResources,resourceGeometry,adjacent} from "./ResourceControls";
import {resourceDisplay} from "./shared-controls";
import {loadedTree} from "../../plugins/files/src/views/main";
import {createFilesClient,decodeFilesPage,type FilesPage} from "../../plugins/files/src/client";

const root:FilesPage={bound:true,state:"first",displayName:"Library",parent:null,nextCursor:null,hideWindowsShortcutFiles:true,items:[
 {title:"10.txt",id:"10.txt",kind:"file"},{title:"2.txt",id:"2.txt",kind:"file"},{title:"Work",id:"Work",kind:"directory"}
]};
test("目录排序维持文件夹优先和数字顺序",()=>{
 const ordered=(sort:"name"|"type"|"default",descending=false)=>sortResources(root.items,resourceDisplay({sort,descending}),"zh").map(row=>row.id).join(",");
 expect(ordered("default")).toBe("10.txt,2.txt,Work");
 expect(ordered("name")).toBe("Work,2.txt,10.txt");
 expect(ordered("type",true)).toBe("Work,10.txt,2.txt");
});
test("已载入的分支参与筛选并带回祖先",()=>{
 const loaded=new Map([["",root]]);
 const rows=(term:string)=>loadedTree(loaded,new Set(),term).map(row=>row.id).join(",");
 expect(rows("draft")).toBe("");
 loaded.set("Work",{...root,parent:"Work",items:[{title:"Draft",id:"Work/Draft",kind:"file"}]});
 expect(rows("draft")).toBe("Work,Work/Draft");
 expect(rows("")).toBe("10.txt,2.txt,Work");
});
test("双向排列键盘步长与触控高度独立于宽度",()=>{
 for(const width of [539,540,541]){
  expect(resourceGeometry(width,360,resourceDisplay(),true,false).cellHeight).toBe(30);
  expect(resourceGeometry(width,360,resourceDisplay(),true,true).cellHeight).toBe(44);
 }
 expect(adjacent("Shift",2,12,4,false)).toBe(2);
 expect(adjacent("ArrowRight",3,12,4,false)).toBe(3);
 expect(adjacent("ArrowDown",3,12,4,false)).toBe(7);
 expect(adjacent("ArrowRight",3,12,4,true)).toBe(7);
 expect(adjacent("ArrowDown",3,12,4,true)).toBe(3);
 expect(adjacent("Home",3,12,4,true)).toBe(0);
 expect(adjacent("End",3,12,4,true)).toBe(11);
});
test("目录拒绝非法游标、伪造行、重复键、错误父级和越限页",()=>{
 for(const patch of [{nextCursor:"01"},{nextCursor:"4097"},{nextCursor:"0"},{parent:"Other"},{items:[...root.items,...root.items]},
  {items:[{...root.items[0],title:"wrong"}]},{items:[{id:"x".repeat(256),title:"x".repeat(256),kind:"file"}]},{long:"x".repeat(8192)}]){
  let failed=false;
  try{decodeFilesPage({...root,...patch});}catch{failed=true;}
  expect(failed).toBe(true);
 }
});
test("换授权或错误请求父级时拒收跨页结果",async()=>{
 for(const parent of ["","Other"]){
  let calls=0,failed=false;
  const client=createFilesClient(async()=>++calls===1?{...root,nextCursor:"3"}:{...root,state:"second"});
  try{await client.all(parent);}catch{failed=true;}
  expect(failed).toBe(true);expect(calls).toBe(parent?1:2);
 }
});
