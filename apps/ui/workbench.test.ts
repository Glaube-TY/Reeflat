import {test,expect} from "nsh/test";
import {clearProjections,invoke,panelGeometry,peekLayouts,readLayouts} from "./workbench";

const panels=["x","y","z"].map(panelId=>({workspaceId:"w",panelId,moduleKey:"sample",viewKey:"main"}));
const current=()=>true;

test("前台与预读复用两路几何读取，顺序不随回包或后台取消改变",async()=>{
 clearProjections();
 let resume!:()=>void,visible=true;
 const hold=new Promise<void>(resolve=>resume=resolve),calls:string[]=[];
 const request=async<T>(operation:string,input:object={},abort?:AbortSignal,ticket?:Parameters<typeof invoke>[3])=>{
  expect(operation).toBe("platform.workspaces.layout.read");
  const {panelId}=input as {panelId:string};
  calls.push(panelId);
  await hold;
  expect(ticket?.active()).toBe(true);
  return {layout:null,layoutState:panelId} as T;
 };
 const warm=readLayouts("w","ctx",panels,[],()=>visible,undefined,request).catch(reason=>reason.message);
 const active=readLayouts("w","ctx",panels,[],current,undefined,request);
 expect(calls).toEqual(["x","y"]);
 visible=false;
 panelGeometry(panels[0],"ctx",[]).save({layout:null,layoutState:"new"});
 resume();
 expect(await warm).toBe("cancelled");
 expect((await active).map(item=>item.layoutState)).toEqual(["new","y","z"]);
 expect(await readLayouts("w","ctx",panels,[],current,undefined,request)).toEqual(peekLayouts("w","ctx",panels,[]));
 expect(calls).toEqual(["x","y","z"]);
 expect(peekLayouts("w","other",panels,[]).every(value=>!value)).toBe(true);
 clearProjections();
});

test("撤权或切页后丢弃尚未开始与迟到的几何读取",async()=>{
 for(const revoked of [true,false]){
  clearProjections();
  let active=true,calls=0,resume!:()=>void;
  const gate=new Promise<void>(resolve=>resume=resolve);
  const request=async<T>(operation:string,input:object={},abort?:AbortSignal,ticket?:Parameters<typeof invoke>[3])=>{
   calls++;
   await gate;
   expect(ticket?.active()).toBe(false);
   return {layoutState:"stale",layout:null} as T;
  };
  const pending=readLayouts("w","ctx",panels,[],()=>active,undefined,request).catch(reason=>reason.message);
  if(revoked)clearProjections();else active=false;
  resume();
  expect(await pending).toBe("cancelled");
  expect(calls).toBe(2);
  expect(peekLayouts("w","ctx",panels,[]).every(value=>!value)).toBe(true);
 }
});

test("挂起与失败的布局只占用自己的默认位置，不覆盖缓存",async()=>{
 clearProjections();
 const request=async<T>(operation:string,input:object={})=>{
  const {panelId}=input as {panelId:string};
  if(panelId==="x")return new Promise<T>(()=>{});
  if(panelId==="y")throw Error("unavailable");
  return {layout:null,layoutState:panelId} as T;
 };
 const rows=await readLayouts("w","ctx",panels,[],current,undefined,request);
 expect(rows.map(row=>row.layoutState)).toEqual(["","","z"]);
 expect(peekLayouts("w","ctx",panels,[]).map(row=>!!row)).toEqual([false,false,true]);
 clearProjections();
});

test("仍有可见消费者时保留合并请求，最后一位退出立即取消",async()=>{
 clearProjections();
 const first=new AbortController(),second=new AbortController();
 let count=0,cancelled=0;
 const request=async<T>(operation:string,input:object={},abort?:AbortSignal,ticket?:Parameters<typeof invoke>[3])=>{
  count++;
  ticket?.expired.catch(()=>cancelled++);
  return new Promise<T>(()=>{});
 };
 const watch=(owner:AbortController)=>readLayouts("w","ctx",panels,[],current,owner.signal,request).catch(reason=>reason.message);
 const a=watch(first),b=watch(second);
 first.abort();
 await Promise.resolve();
 expect(count).toBe(2);expect(cancelled).toBe(0);
 second.abort();
 expect(await Promise.all([a,b])).toEqual(["cancelled","cancelled"]);
 expect(cancelled).toBe(2);
});
