import {test,expect} from "nsh/test";
import {createWorkspaceRecovery} from "./WorkspaceRecovery";
import type {Workbench} from "./workbench";

const original="01000000-0000-7000-8000-000000000001";
const workspaceId="01000000-0000-7000-8000-000000000002";
const workbench:Workbench={context:"fixture-context",state:"shared-state",selectionState:"selection",activeWorkspaceId:workspaceId,
 preferences:{id:null,revision:0,globalThemeKey:"",workspaceSidebarVisible:true,panelHeadersVisible:true},
 workspaces:[{id:workspaceId,name:"Saved"}],panels:[]};

test("重开保留原意图，未决时阻止同范围，也不改写其他范围",async()=>{
 const calls:{operation:string;input:object}[]=[];
 let outcome:"unknown"|"rejected"="unknown",retained=true;
 const result=()=>({requestId:original,operation:"workspace",createdAt:1,outcome,input:{workspaceId,name:"Retained"}});
 const bus=async<T,>(operation:string,input:object={})=>{
  calls.push({operation,input});
  if(operation==="platform.workspaces.pending")return (retained?[result()]:[]) as T;
  if(operation==="platform.workspaces.outcome")return result() as T;
  if(operation==="platform.workspaces.forget"){retained=false;return null as T;}
  throw Error("unexpected_operation");
 };
 const recovery=createWorkspaceRecovery(bus,async()=>workbench);
 await recovery.refresh(workbench);
 expect(recovery.entries(workbench)[0].input.name).toBe("Retained");
 expect(recovery.blocked(workbench,"change",{workspaceId})).toBe(true);
 expect(recovery.blocked(workbench,"change",{workspaceId:""})).toBe(true);
 expect(recovery.blocked(workbench,"change",{workspaceId:"other"})).toBe(false);
 expect(recovery.blocked(workbench,"preferences",{})).toBe(false);
 const rejected=async(action:()=>Promise<unknown>)=>{try{await action();return false;}catch{return true;}};
 expect(await rejected(()=>recovery.before(workbench,"change",{workspaceId}))).toBe(true);
 expect(await rejected(()=>recovery.before(workbench,"change",{action:"reorder",order:[workspaceId,"other"]}))).toBe(true);
 expect(await rejected(()=>recovery.before(workbench,"change",{workspaceId:"other"}))).toBe(false);
 expect(await rejected(()=>recovery.before(workbench,"preferences",{}))).toBe(false);
 expect(await rejected(()=>recovery.adopt(workbench,recovery.entries(workbench)[0]))).toBe(true);
 expect(calls.some(call=>call.operation==="platform.workspaces.forget")).toBe(false);
 outcome="rejected";
 await recovery.refresh(workbench);
 const saved=await recovery.adopt(workbench,recovery.entries(workbench)[0]);
 expect(saved.workspaces[0].name).toBe("Saved");
 expect(recovery.entries(workbench)).toHaveLength(0);
 expect(calls.filter(call=>call.operation==="platform.workspaces.forget").map(call=>call.input)).toEqual([{context:workbench.context,requestId:original}]);
 expect(calls.every(call=>call.operation!=="platform.workspaces.change")).toBe(true);
});

test("重新核对已成功的原请求后显式采纳，不发送原写入",async()=>{
 const calls:string[]=[];
 const saved={...workbench,workspaces:[{id:workspaceId,name:"Confirmed"}]};
 const retained={requestId:original,operation:"workspace",createdAt:1,outcome:"confirmed",input:{workspaceId,name:"Confirmed"}};
 const request=async<T,>(operation:string)=>{
  calls.push(operation);
  if(operation==="platform.workspaces.pending")return [retained] as T;
  if(operation==="platform.workspaces.outcome")return retained as T;
  if(operation==="platform.workspaces.forget")return null as T;
  throw Error("unexpected_operation");
 };
 const recovery=createWorkspaceRecovery(request,async()=>saved);
 await recovery.refresh(workbench);
 expect(calls).toEqual(["platform.workspaces.pending","platform.workspaces.outcome"]);
 expect((await recovery.adopt(workbench,recovery.entries(workbench)[0])).workspaces[0].name).toBe("Confirmed");
 expect(calls).toEqual(["platform.workspaces.pending","platform.workspaces.outcome","platform.workspaces.outcome","platform.workspaces.forget"]);
});
