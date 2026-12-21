import {expect,test} from "nsh/test";
import {launcherSource} from "../../plugins/launcher/src/views/main";
import {createLauncherClient} from "../../plugins/launcher/src/client";
import {resourceDisplay} from "./shared-controls";
import {opensOnPress,resourceGeometry} from "./ResourceControls";
import {connectView,type Surface} from "./view-host";

test("启动来源按当前宿主能力降级",()=>{
 expect(launcherSource("desktop",["system.desktop.list"])).toBe("desktop");
 expect(launcherSource("desktop",["system.links.open"])).toBe("custom");
 expect(launcherSource("folder",[])).toBe("custom");
 expect(launcherSource("folder",["system.resources.read"])).toBe("folder");
});
test("纵排容纳全部列，极窄时按行展示",()=>{
 const column=resourceDisplay({flow:"column"});
 expect(resourceGeometry(540,300,column,false,false,51).count).toBe(13);
 expect(resourceGeometry(540,300,column,false,false,51).horizontal).toBe(false);
 expect(resourceGeometry(320,300,column,false,true,51).column).toBe(false);
 expect(resourceGeometry(540,300,column,false,false).horizontal).toBe(true);
});
test("启动项触摸与精细指针分流，浏览器仅对有效链接单击",()=>{
 const item={id:"1",kind:"link" as const,title:"Link",uri:"https://example.invalid/"};
 expect(opensOnPress(item,1,false,false)).toBe(false);
 expect(opensOnPress(item,2,false,false)).toBe(true);
 expect(opensOnPress(item,0,false,false)).toBe(true);
 expect(opensOnPress(item,1,true,false)).toBe(true);
 expect(opensOnPress({...item,uri:"file:invalid"},1,false,true)).toBe(false);
});
test("启动器分页越过空页与重复项",async()=>{
 let reads=0;
 const row={kind:"file",title:"Program",id:"item"};
 const client=createLauncherClient(async()=>({source:"desktop",bound:true,items:reads++?[row]:[],nextCursor:reads===3?null:String(reads)}));
 expect((await client.all("desktop")).items).toEqual([row]);
 expect(reads).toBe(3);
});
test("新增网站仅在对应表单确认并完成后触发一次来源切换",async()=>{
 for(const [ok,confirmed,request] of [[true,false,"a"],[false,true,"a"],[true,true,"b"],[true,true,"a"]] as const){
  const surface:Surface={moduleKey:"launcher",viewKey:"main",mount:"mobilePrimary",surfaceId:"s",sessionId:"x",generation:1,contentRevision:1,readOnly:false,trustedBuiltin:true,dialogRequestId:"a"};
  let closed!:(ok:boolean,confirmed?:boolean)=>void,saves=0;
  const session=connectView(surface,"zh",0,async()=>surface,()=>{},async<T,>()=>surface as T,(_view,_locale,_focus,_bar,step)=>{closed=step!.closed;});
  session.afterDialog(request,value=>{if(value)saves++;});
  await session.refresh();
  expect(saves).toBe(0);
  closed(ok,confirmed);closed(true,true);
  expect(saves).toBe(ok&&confirmed&&request==="a"?1:0);
  session.close();
 }
});
