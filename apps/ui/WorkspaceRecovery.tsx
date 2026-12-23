import {Scroll,View,signal,windowSize} from "nsh";
import {Button} from "./ShellControls";
import {Label,Row} from "./SettingsControls";
import {translate} from "./language";
import {invoke,readWorkbench,type Locale,type Workbench,type WorkbenchRecovery} from "./workbench";

type PendingWorkspace={requestId:string;operation:"workspace"|"preferences";createdAt:number;outcome:"unknown"|"confirmed"|"rejected"};
type HeldWorkspace=PendingWorkspace&{input:Record<string,unknown>};
type RecoveryState={context:string;entries:HeldWorkspace[];failed:boolean};

function targets(record:Record<string,unknown>){
 if(record.action==="reorder"&&Array.isArray(record.order)&&record.order.every(id=>typeof id==="string"))return record.order as string[];
 return [typeof record.workspaceId==="string"&&record.workspaceId?record.workspaceId:"*"];
}

function overlaps(left:Record<string,unknown>,right:Record<string,unknown>){
 return targets(left).some(first=>targets(right).some(second=>first===second||first==="*"||second==="*"));
}

function valid(value:PendingWorkspace){
 return value&&typeof value.requestId==="string"&&/^[a-f0-9-]{36}$/.test(value.requestId)
  &&(value.operation==="workspace"||value.operation==="preferences")
  &&Number.isSafeInteger(value.createdAt)&&value.createdAt>=0
  &&["unknown","confirmed","rejected"].includes(value.outcome);
}

export function createWorkspaceRecovery(request=invoke,read=readWorkbench){
 const state=signal<RecoveryState>({context:"",entries:[],failed:false});
 const checking=signal(false);
 let revision=0,flight:Promise<void>|undefined,flightContext="";
 function entries(workbench:Workbench){
  return state().context===workbench.context?state().entries:[];
 }
 function refresh(workbench:Workbench){
  const context=workbench.context;
  if(flight&&flightContext===context)return flight;
  const round=++revision;
  if(state().context!==context)state.set({context,entries:[],failed:false});
  checking.set(true);
  const operation=(async()=>{
   try{
    const pending=await request<PendingWorkspace[]>("platform.workspaces.pending",{context});
    if(!Array.isArray(pending)||pending.length>128||pending.some(row=>!valid(row))||new Set(pending.map(row=>row.requestId)).size!==pending.length)throw Error("invalid_response");
    const known=new Map(entries(workbench).map(row=>[row.requestId,row]));
    const updated:HeldWorkspace[]=[];
    for(const entry of pending){
     const row=await request<HeldWorkspace|null>("platform.workspaces.outcome",{context,requestId:entry.requestId}).catch(()=>null);
     if(round!==revision)return;
     if(row&&valid(row)&&row.operation===entry.operation&&row.requestId===entry.requestId&&row.input&&typeof row.input==="object"&&!Array.isArray(row.input))updated.push(row);
     else updated.push({...entry,outcome:"unknown",input:known.get(entry.requestId)?.input??{}});
    }
    if(round===revision)state.set({context,entries:updated,failed:false});
   }catch{
    if(round===revision)state.set({context,entries:entries(workbench),failed:true});
   }finally{
    if(round===revision){checking.set(false);flight=undefined;}
   }
  })();
  flightContext=context;flight=operation;
  return operation;
 }
 function blocked(workbench:Workbench,operation:"change"|"preferences",input:object){
  return state().failed||state().context!==workbench.context||entries(workbench).some(row=>
   operation==="preferences"?row.operation==="preferences":row.operation==="workspace"&&overlaps(row.input,input as Record<string,unknown>));
 }
 async function before(workbench:Workbench,operation:"change"|"preferences",input:object){
  if(state().context!==workbench.context||checking())await refresh(workbench);
  if(blocked(workbench,operation,input))throw Error("protected_input");
 }
 async function adopt(workbench:Workbench,entry:HeldWorkspace){
  if(checking()||entry.outcome==="unknown"||!entries(workbench).some(row=>row.requestId===entry.requestId))throw Error("protected_input");
  const round=revision;
  checking.set(true);
  try{
   const current=await read();
   if(current.context!==workbench.context)throw Error("conflict");
   const row=await request<HeldWorkspace|null>("platform.workspaces.outcome",{context:current.context,requestId:entry.requestId});
   if(round!==revision||state().context!==current.context||!row||!valid(row)||row.requestId!==entry.requestId||row.operation!==entry.operation||row.outcome==="unknown")throw Error("protected_input");
   await request("platform.workspaces.forget",{context:current.context,requestId:row.requestId});
   if(round!==revision||state().context!==current.context)throw Error("protected_input");
   state.set({context:current.context,entries:entries(current).filter(previous=>previous.requestId!==row.requestId),failed:false});
   return current;
  }finally{if(round===revision)checking.set(false);}
 }
 return {entries,checking,blocked,failed:(workbench:Workbench)=>state().context===workbench.context&&state().failed,refresh,before,adopt} satisfies WorkbenchRecovery&Record<string,unknown>;
}
export type WorkspaceRecovery=ReturnType<typeof createWorkspaceRecovery>;

export function WorkspaceRecoveryPanel(p:{recovery?:WorkspaceRecovery;current:()=>Workbench;locale:()=>Locale;preferences?:boolean;adopted:(current:Workbench,entry:HeldWorkspace)=>void}){
 const rows=()=>p.recovery?.entries(p.current()).filter(row=>(row.operation==="preferences")===!!p.preferences)??[];
 const failed=()=>p.recovery?.failed(p.current())??false;
 const t=(key:string)=>translate(p.locale(),"workbench."+key);
 const name=(row:HeldWorkspace)=>{
  const restored=row.input.name;
  return typeof restored==="string"&&restored.trim()?restored:
   p.current().workspaces.find(entry=>entry.id===row.input.workspaceId)?.name??t(p.preferences?"settings":"workspaces");
 };
 const status=(row:HeldWorkspace)=>t(row.outcome==="unknown"?"theOriginalChangeIsStillUnconfirmedYourInput":
  row.outcome==="confirmed"?"originalWorkspaceChangeConfirmed":"originalWorkspaceChangeRejected");
 const refresh=()=>void p.recovery?.refresh(p.current());
 return <>{p.recovery&&(rows().length>0||failed())&&<Scroll style={{maxHeight:Math.max(96,Math.floor(windowSize().height*.28)),flexShrink:0}}><View role="status" style={{paddingHorizontal:8,paddingVertical:4,gap:4}}>
  {failed()&&<Row first inset stack title={t("cannotConfirmRetainedChangesCheckState")}><Button label={t("checkState2")} disabled={p.recovery.checking()} press={refresh}/></Row>}
  {rows().map(row=><Row first inset stack title={name(row)} detail={status(row)}>
   <View class="flex-row flex-wrap" style={{gap:4}}>
    <Button variant="text" label={t("checkState2")} disabled={p.recovery?.checking()} press={refresh}/>
    {row.outcome!=="unknown"&&<Button variant="text" label={t("useSavedWorkspaceState")} disabled={p.recovery?.checking()} press={async()=>{
     try{const current=await p.recovery?.adopt(p.current(),row);if(current)p.adopted(current,row);}
     catch{refresh();throw Error("protected_input");}
    }}/>}
   </View>
  </Row>)}
 </View></Scroll>}</>;
}
