import {expect,test} from "nsh/test";
import {connectView,sameSurface,navigationReceipt,type Surface} from "./view-host";
import {hasView} from "./PluginView";
import {summaryList} from "./shared-controls";
import {light,dark} from "./kestrel";
import {DialogSession} from "./dialog-session";

const mounted:Surface={moduleKey:"tasks",viewKey:"main",mount:"mobilePrimary",surfaceId:"a",sessionId:"s",generation:1,contentRevision:1,readOnly:false,trustedBuiltin:true};

test("原生注册表拒绝缺失视图，导航回执区分面板与代次",()=>{
 expect(hasView({moduleKey:"welcome",viewKey:"main"})).toBe(true);
 for(const route of ["notes/main","notes/recent","notes/topic","notes/favorites","tasks/main","tasks/today"]){
  const [moduleKey,viewKey]=route.split("/");
  expect(hasView({moduleKey,viewKey})).toBe(moduleKey==="notes");
 }
 expect(sameSurface(mounted,{...mounted,generation:2})).toBe(false);
 expect(navigationReceipt(mounted)).toEqual({targetSurfaceId:"a",targetGeneration:1});
 expect(navigationReceipt({...mounted,mount:"desktop",panelId:"p"})).toEqual({panelId:"p"});
});

test("跨视图详情只提交一次，未保存内容可以阻止离开",async()=>{
 const calls:string[]=[];
 const target={moduleKey:"notes",viewKey:"main",detail:{operationKey:"open-note",entityId:"note"}};
 const session=connectView({...mounted},"zh",0,async route=>{calls.push(route.moduleKey);return {...mounted,surfaceId:"b"};},()=>{},async<T,>(key:string,input?:object)=>{
  calls.push(key);
  if(key.endsWith("complete"))expect(input).toEqual({surfaceId:"a",requestId:"nav",targetSurfaceId:"b",targetGeneration:1});
  return {...mounted,navigation:{...target,id:"nav"}} as T;
 });
 session.bind(async()=>{},async()=>false);
 expect(await session.leave()).toBe(false);
 await session.refresh();
 expect(calls).toEqual(["platform.views.describe","platform.views.navigation.claim","notes","platform.views.navigation.complete"]);
 session.close();
 let failed=false;
 try{await session.deliver(target);}catch{failed=true;}
 expect(failed).toBe(true);
});

test("摘要按服务排序并去重，过期翻页不得串入其他选项",async()=>{
 const list=summaryList(()=>{});
 const one={id:"1",title:"甲"},two={id:"2",title:"乙"};
 let resume!:()=>void;
 await list.refresh("updated",true,async()=>({items:[two,one,one],next:async()=>{await new Promise<void>(resolve=>resume=resolve);return {items:[two]};}}));
 expect(list.state().rows).toEqual([two,one]);
 const old=list.more();
 await list.refresh("created",true,async()=>({items:[one]}));
 resume();await old;
 expect(list.state().rows).toEqual([one]);
 list.dispose();
});

test("受保护表单按修订拼接跨块中文草稿",async()=>{
 const bytes=new TextEncoder().encode(JSON.stringify({title:"文档"}));
 const session=await DialogSession.open(async(action,input)=>{
  expect(action).toBe("read");
  if(!input?.part)return {ok:true,result:{revision:4,textBytes:0,valuesBytes:bytes.length}};
  expect(input.revision).toBe(4);
  const offset=Number(input.offset);
  const contentBase64=btoa(String.fromCharCode(...bytes.slice(offset,offset+2)));
  return {ok:true,result:{offset,totalBytes:bytes.length,contentBase64}};
 });
 expect(session.saved.values).toEqual({title:"文档"});
});

test("浅深色普通、密码和搜索输入框占位字对比度至少 4.5",()=>{
 function luminance(color:string){
  const [r,g,b]=[1,3,5].map(i=>parseInt(color.slice(i,i+2),16)/255).map(v=>v<=0.04045?v/12.92:((v+0.055)/1.055)**2.4);
  return .2126*r+.7152*g+.0722*b;
 }
 for(const theme of [light,dark]){
  const ink=luminance(theme["text-secondary"]);
  for(const color of [theme["input-bg"],theme["surface-soft"],theme.surface]){
   const fill=luminance(color);
   expect((Math.max(fill,ink)+.05)/(Math.min(fill,ink)+.05)>=4.5).toBe(true);
  }
 }
});
