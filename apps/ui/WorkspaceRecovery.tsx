import {Input} from "nsh/base";
import {appearanceTokens as theme} from "./native-appearance";
import {feedback} from "./Notifications";
import {layers,presentLayer,focusRing,layerOpen} from "./LayerHost";
import {Scroll,View,Text,signal,windowSize,effect,cleanup,untracked,type ViewRef} from "nsh";
import {Button,confirmAction,shellTitlebar} from "./ShellControls";
import {Label,type SettingsScope} from "./SettingsControls";
import {translate} from "./language";
import {allocate,verifyBaseline,transact,invoke,readWorkbench,type Locale,type Workbench,type WorkbenchRecovery} from "./workbench";

type PendingWorkspace={requestId:string;operation:"workspace"|"preferences";createdAt:number;outcome:"unknown"|"confirmed"|"rejected"};
type HeldWorkspace=PendingWorkspace&{error?:string;input:Record<string,unknown>};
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
 const uncertain=new Map<string,HeldWorkspace>();
 function protect(current:Workbench,operation:"change"|"preferences",requestId:string,input:object){
  if(state().context!==current.context)return;
  const row:HeldWorkspace={operation:operation==="change"?"workspace":"preferences",requestId,input:{...input},outcome:"unknown",createdAt:Date.now()};
  uncertain.set(requestId,row);
  state.set({...state(),entries:[...entries(current).filter(item=>item.requestId!==requestId),row]});
 }
 let revision=0,flight:Promise<void>|undefined,flightContext="";
 function entries(workbench:Workbench){
  return state().context===workbench.context?state().entries:[];
 }
 function refresh(workbench:Workbench){
  const context=workbench.context;
  if(flight&&flightContext===context)return flight;
  const round=++revision;
  if(state().context!==context){uncertain.clear();state.set({context,entries:[],failed:false});}
  checking.set(true);
  const operation=(async()=>{
   try{
    const pending=await request<PendingWorkspace[]>("platform.workspaces.pending",{context});
    if(!Array.isArray(pending)||pending.length>128||pending.some(row=>!valid(row))||new Set(pending.map(row=>row.requestId)).size!==pending.length)throw Error("invalid_response");
    const known=new Map(entries(workbench).map(row=>[row.requestId,row]));
    const updated:HeldWorkspace[]=[];
    for(const row of uncertain.values())if(!pending.some(item=>item.requestId===row.requestId))pending.push(row);
    for(const entry of pending){
     const row=await request<HeldWorkspace|null>("platform.workspaces.outcome",{context,requestId:entry.requestId}).catch(()=>null);
     if(round!==revision)return;
     if(row&&valid(row)&&row.operation===entry.operation&&row.requestId===entry.requestId&&row.input&&typeof row.input==="object"&&!Array.isArray(row.input)){updated.push(row);uncertain.delete(row.requestId);}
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
   if(round!==revision||state().context!==current.context||!row||!valid(row)||row.requestId!==entry.requestId||row.operation!==entry.operation||row.outcome!==entry.outcome||JSON.stringify(row.input)!==JSON.stringify(entry.input))throw Error("protected_input");
   await request("platform.workspaces.forget",{context:current.context,requestId:row.requestId});
   if(round!==revision||state().context!==current.context)throw Error("protected_input");
   state.set({context:current.context,entries:entries(current).filter(previous=>previous.requestId!==row.requestId),failed:false});
   return current;
  }finally{if(round===revision)checking.set(false);}
 }
 return {resolved:undefined as undefined|((id:string)=>void),entries,checking,blocked,failed:(workbench:Workbench)=>state().context===workbench.context&&state().failed,refresh,before,adopt,protect} satisfies WorkbenchRecovery&Record<string,unknown>;
}
export type WorkspaceRecovery=ReturnType<typeof createWorkspaceRecovery>;

type ReviewOptions={recovery:WorkspaceRecovery;current:()=>Workbench;locale:()=>Locale;mobile:boolean;reload:()=>Promise<void>;resolved?:(id:string)=>void};
export function recoveryCount(options:Pick<ReviewOptions,"current">&{recovery?:WorkspaceRecovery}){
 const {recovery,current}=options;
 return recovery?recovery.entries(current()).length||Number(recovery.failed(current())):0;
}
export function RecoveryBadge(p:{current:()=>Workbench;recovery?:WorkspaceRecovery}){
 return <>{recoveryCount(p)>0&&<Text class="absolute" style={{right:-4,top:-2,pointerEvents:"none",textAlign:"center",minWidth:16,paddingHorizontal:3,lineHeight:16,fontSize:12,borderRadius:8,backgroundColor:theme().danger,color:theme()["button-danger-text"]}}>{String(recoveryCount(p))}</Text>}</>;
}
export function watchRecovery(p:ReviewOptions){
 const seen=new Set<string>();
 let toast:number|undefined;
 effect(()=>{
  const count=recoveryCount(p);
  const fresh=p.recovery.entries(p.current()).map(row=>row.requestId+row.outcome).filter(id=>!seen.has(id));
  const failed=p.recovery.failed(p.current())&&!seen.has("failed");
  untracked(()=>{
   if(!count){if(toast)feedback.close(toast);seen.clear();return;}
   if(!fresh.length&&!failed)return;
   for(const id of fresh)seen.add(id);
   if(failed)seen.add("failed");
   const zh=p.locale()==="zh";
   toast=feedback.show(zh?"有工作区更改需要核对":"Review pending workspace changes",{key:"workspace-review",duration:10000,tone:"warning",action:{label:zh?"查看":"Review",run:()=>reviewChanges(p)}});
  });
 });
 cleanup(()=>{if(toast)feedback.close(toast);});
}
export function RecoveryEntry(props:{scope:SettingsScope}){
 const scope=props.scope;
 let trigger:ViewRef;
 const zh=()=>scope.locale()==="zh";
 return <View class="flex-row items-center justify-between" style={{height:48,paddingHorizontal:12}}>
  <Label text={(zh()?"工作区更改":"Workspace changes")+" · "+recoveryCount(scope)}/>
  <Button testID="review-changes" width={72} bind={node=>trigger=node} height={44} variant="text" label={zh()?"查看":"Review"} press={()=>scope.recovery&&reviewChanges({...scope,recovery:scope.recovery,mobile:!!scope.seed.mobile},trigger)}/>
 </View>;
}
function reviewChanges(p:ReviewOptions,origin?:ViewRef){
 const key="workspace-review";
 if(layerOpen(key))return;
 const reminder=feedback.visible().find(item=>item.key===key);
 if(reminder)feedback.close(reminder.id);
 const focus=focusRing(),sheet=()=>p.mobile||windowSize().width<=600;
 let close:ViewRef;
 presentLayer({key,kind:"modal",placement:sheet()?"bottom":"center",keyboard:true,titlebar:shellTitlebar(),initialFocus:()=>close?.focus(),returnFocus:()=>origin?.focus(),focusables:focus.items,focusedIndex:focus.index,
 content:()=>{
  const zh=p.locale()==="zh",recovery=p.recovery;
  const rows=()=>recovery.entries(p.current()),failed=()=>recovery.failed(p.current());
  const problem=signal(false),saved=signal<Workbench|undefined>(undefined);
  let reading=0;
  const check=async()=>{
   const ticket=++reading;
   problem.set(false);saved.set(undefined);
   await recovery.refresh(p.current());
   try{
    const next=await readWorkbench();
    if(next.context!==p.current().context)throw Error("conflict");
    if(ticket===reading)saved.set(next);
   }catch{if(ticket===reading)problem.set(true);}
  };
  void Promise.resolve().then(check);
  function entry(row:HeldWorkspace){
   const input=row.input;
   const name=typeof input.name==="string"?input.name:p.current().workspaces.find(w=>w.id===input.workspaceId)?.name??(zh?"工作台设置":"Workbench settings");
   const status=translate(p.locale(),"workbench."+(row.outcome==="unknown"?"theOriginalChangeIsStillUnconfirmedYourInput":row.outcome==="confirmed"?"originalWorkspaceChangeConfirmed":"originalWorkspaceChangeRejected"));
   const stored=()=>saved()?.workspaces.find(w=>w.id===input.workspaceId)?.name;
   const display=()=>{
    const current=saved()!;
    if(row.operation==="preferences"){
     const yes=zh?"显示":"shown",no=zh?"隐藏":"hidden";
     return [(zh?"侧栏":"Sidebar")+" · "+(current.preferences.workspaceSidebarVisible?yes:no),(zh?"组件标题":"Panel headers")+" · "+(current.preferences.panelHeadersVisible?yes:no)].join(" / ");
    }
    if(input.action==="reorder")return current.workspaces.map(item=>item.name).join(" / ");
    return (zh?"当前工作区名称 · ":"Saved workspace · ")+(stored()??(zh?"未找到":"Not found"));
   };
   const rejected=row.outcome==="rejected";
   const restore=rejected&&typeof input.name==="string"&&(input.action==="rename"||input.action==="create");
   async function resolve(){
    try{
     await recovery.adopt(p.current(),row);
     recovery.resolved?.(row.requestId);
     await p.reload();
    }catch{problem.set(true);await recovery.refresh(p.current());}
   }
   const action=(id:string,label:string,press:()=>unknown,danger=false)=><Button bind={node=>focus.register(row.requestId+id,node)} focus={()=>focus.focus(row.requestId+id)} label={label} height={44} disabled={recovery.checking()||!saved()||failed()||problem()} variant="text" color={danger?theme().danger:undefined} press={press}/>;
   const adopt=zh?"采用已保存状态":"Use saved state",discard=zh?"放弃输入":"Discard input";
   return <View style={{paddingVertical:10,gap:6,borderTopWidth:1,borderColor:theme()["border-soft"]}}>
    <Label bold text={name}/><Label text={status}/>
    {row.error==="conflict"&&<Label small text={zh?"更改与当前状态冲突，请核对后处理。":"The change conflicts with the current state. Review it first."}/>}
    {saved()&&<Label small text={display()}/>}
    {row.outcome!=="unknown"&&<View class="flex-row flex-wrap" style={{gap:16}}>
     {restore&&action("edit",zh?"恢复到输入框":"Restore to editor",()=>editName(saved()!,row))}
     {action("adopt",adopt,()=>rejected?confirmAction(p.locale(),zh?"采用当前状态并移除这份保留输入？":"Use the saved state and remove this retained input?",adopt,()=>resolve()):resolve())}
     {rejected&&action("discard",discard,()=>confirmAction(p.locale(),zh?"放弃这份保留输入？已保存的数据不受影响。":"Discard this input? Saved data will stay unchanged.",discard,()=>resolve()),true)}
    </View>}
   </View>;
  }
  function editName(original:Workbench,row:HeldWorkspace){
   const value=signal(String(row.input.name)),working=signal(false),error=signal(false);
   let composing=false,field:ViewRef;
   const submit=async()=>{
    if(composing||working()||!value().trim())return;
    working.set(true);
    try{
     const fields={action:row.input.action,workspaceId:row.input.workspaceId,name:value().trim()};
     const requestId=await allocate();
     const current=await readWorkbench();
     verifyBaseline(original,current,"change",fields);
     await recovery.adopt(current,row);
     recovery.resolved?.(row.requestId);
     await transact(current,"change",fields,requestId,recovery);
     await layers.dismiss("programmatic");
     await p.reload();
    }catch{error.set(true);await recovery.refresh(p.current());}
    finally{working.set(false);}
   };
   presentLayer({key:"workspace-name",kind:"modal",placement:sheet()?"bottom":"center",keyboard:true,titlebar:shellTitlebar(),beforeClose:reason=>!composing&&(!working()||reason==="programmatic"),initialFocus:()=>field?.focus(),
    content:()=> <View style={{width:Math.min(420,windowSize().width-32),backgroundColor:theme()["dialog-bg"],borderRadius:12,padding:16,gap:12}}>
     <Label bold text={zh?"编辑工作区名称":"Edit workspace name"}/>
     <Input ref={node=>field=node} value={value()} accessibilityLabel={zh?"工作区名称":"Workspace name"} maxLength={1024} onChange={event=>value.set(event.value)} onCompositionChange={event=>{composing=event.composing;layers.composition(composing);}} style={{height:44,color:theme().text,backgroundColor:theme()["input-bg"],paddingHorizontal:10}}/>
     <Label small text={zh?"提交会清除原拒绝记录，并作为新更改发送。":"Submitting clears the rejected request and sends a new change."}/>
     {error()&&<Label danger text={zh?"请核对保存状态。":"Check the save status."}/>}
     <Button height={44} variant="primary" label={zh?"提交新更改":"Submit new change"} disabled={working()||error()} press={submit}/>
     <Button height={44} label={zh?"返回":"Back"} disabled={working()} press={()=>layers.dismiss("programmatic")}/>
    </View>});
  }
  return <View role="dialog" testID="workspace-review" style={{width:Math.min(560,windowSize().width-32),height:Math.min(440,windowSize().height-shellTitlebar()-64),borderRadius:12,padding:16,gap:8,backgroundColor:theme()["dialog-bg"]}}>
   <View class="flex-row items-center justify-between"><Label bold text={zh?"核对工作区更改":"Review workspace changes"}/>
    <Button height={44} width={44} variant="icon" icon="reeflat-close" label={zh?"关闭":"Close"} bind={node=>{close=node;focus.register("close",node);}} focus={()=>focus.focus("close")} press={()=>layers.dismiss("programmatic")}/></View>
   <Scroll class="flex-1">
    {(failed()||problem())&&<Label danger text={translate(p.locale(),"workbench.cannotConfirmRetainedChangesCheckState")}/>}
    {!rows().length&&!failed()&&!problem()&&!recovery.checking()&&<Label text={zh?"没有待核对的更改":"No changes to review"}/>}
    {rows().map(entry)}
   </Scroll>
   <Button height={44} bind={node=>focus.register("check",node)} focus={()=>focus.focus("check")} label={translate(p.locale(),"workbench.checkState2")} disabled={recovery.checking()} press={check}/>
  </View>;
 }});
}
