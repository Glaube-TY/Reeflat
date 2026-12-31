import {expect,open,test} from "nsh/test";
import {recentPath,spaceFailure,titlebarHeight} from "./Startup";

test("同名数据空间保留区分路径，错误只使用宿主已确认原因",()=>{
 const paths=["D:/Group/Work/Team/Notes","D:/Group/Home/Team/Notes","E:/Team/Notes"];
 expect(paths.map(path=>recentPath(path,paths))).toEqual(["…/Work/Team/Notes","…/Home/Team/Notes","E:/Team/Notes"]);
 expect(recentPath("D:\\Team\\Notes",["D:\\Team\\Notes","E:\\Team\\Notes"])).toBe("D:\\Team\\Notes");
 expect(spaceFailure(new Error("cancelled"),"zh")).toBe("");
 expect(spaceFailure(new Error("permission_denied"),"zh")).toBe("没有此文件夹的读写权限。");
 expect(spaceFailure(new Error("directory_unavailable"),"zh")).toBe("找不到此文件夹，请检查路径或设备连接。");
 expect(spaceFailure(new Error("non_empty_directory"),"zh")).toBe("此文件夹非空，请选择空文件夹或已有的数据空间。");
 expect(spaceFailure(new Error("incompatible_root"),"zh")).toBe(spaceFailure(new Error("unknown"),"zh"));
});

test("最近记录悬停显示独立操作，取消移除不调用目录选择",async()=>{
 const actions:string[]=[];
 const app=await open("./App.tsx",{platform:"windows",width:900,height:610,host:{handlers:{
  ready:()=>JSON.stringify({desktop:true,safe:true,language:"zh",picker:["D:/Work/Notes"]}),
  "window.control":()=>JSON.stringify({maximized:false,focused:true,fullscreen:false}),
  "window.space":(action:unknown)=>{actions.push(String(action));return "";},
 }}});
 try{
  await app.waitFor("text:Notes");
  expect(app.layout("id:titlebar-close")?.width).toBe(46);
  expect(app.layout("id:titlebar-close")?.height).toBe(titlebarHeight-1);
  await app.hover("text:Notes");
  app.onDialog(()=>"取消");
  await app.press("id:从最近列表移除 Notes");
  await app.waitUntil(()=>app.dialogs().length===1);
  expect(app.dialogs()[0].buttons).toEqual(["取消","仅从列表移除"]);
  expect(actions).toEqual([]);
  await app.press("text:Notes");
  expect(actions).toEqual(["D:/Work/Notes"]);
 }finally{app.dispose();}
});
