import {Canvas,Text,batch,computed,effect,keymap,untracked,type Signal,View,cleanup,signal,type GestureResponderEvent,type ViewRef} from "nsh";
import {layerOpen} from "./LayerHost";
import {appearanceTokens as theme} from "./native-appearance";
import {Input} from "./FormControls";
import {PluginView,hasView} from "./PluginView";
import {feedback} from "./Notifications";
import {openingQueue} from "./mobile-home";
import {composition,contentReady,accessDenied,confirmViewAccess,cancelViewReads,canSwitchView,protectedView,whenReady,deliverTo,leaveViews,type Destination,type Reach,type Surface} from "./view-host";
import {Button,confirmAction,contextMenu,ring,run,type Item} from "./ShellControls";
import {presentPicker} from "./PanelPicker";
import {translate} from "./language";
import {panelOpenFailure} from "./feedback-copy";
import {resizePoints,resizeSpring} from "./resize-motion";
import {arrange,readingOrder,geometry,overlaps,moveLayout,resizeDirections,resizeLayout,sameGeometry,tilePanels,type LayoutUpdate,type PanelLayout,type ResizeDirection} from "./layout";
import {authorization,panelKey,panelGeometry,peekLayouts,readLayouts,allocate,dragSession,panelInitialLayout,full,initialLayout,placedLayout,duplicateLayout,invoke,layoutJournal,permits,type Declaration,type Locale,type Member,type Plugin,type Snapshot,type Workbench} from "./workbench";

type Phase="loading"|"ready"|"failed"|"disabled";
interface Panel extends Member {box:Signal<PanelLayout>;saved:PanelLayout;state:string;failure?:unknown;plugin?:Plugin;view?:Declaration;surface:Signal<Surface|undefined>;phase:Signal<Phase>}
type Layouts=Record<string,PanelLayout>;
export type BoardActions={reach:Reach;reachNotice:(target:Destination,valid:()=>boolean,existing:boolean)=>Promise<Surface>;leave:()=>Promise<boolean>;frameReady:()=>boolean;panelReady:(panelId:string)=>boolean;canSwitch:()=>boolean;protected:()=>boolean};
export type BoardProps={workspaceId:string;visible:boolean;entering:boolean;mounted:()=>void;locale:Locale;assistant?:import("./assistant").AssistantNavigation;current:Workbench;plugins:Plugin[];top:number;settings:()=>void;edit:boolean;setEdit:(next:boolean)=>void;attach:(actions:BoardActions)=>void;change:(fields:object,after?:()=>Promise<void>,append?:(member:Member)=>Promise<void>,valid?:()=>boolean)=>Promise<void>};
function ResizeHandle(props:{offset:(side:"left"|"right"|"top"|"bottom")=>number;direction:ResizeDirection;start:(event:GestureResponderEvent,direction:ResizeDirection)=>void}){
 const progress=signal(0),d=props.direction.toLowerCase();
 let velocity=0,frame=0;
 function animate(target:number){
  cancelAnimationFrame(frame);let previous=Date.now();
  const step=()=>{
   const now=Date.now(),next=resizeSpring(progress(),velocity,target,(now-previous)/1000);
   previous=now;velocity=next.velocity;progress.set(next.value);
   if(!next.resting)frame=requestAnimationFrame(step);
  };
  frame=requestAnimationFrame(step);
 }
 cleanup(()=>cancelAnimationFrame(frame));
 return <View class="absolute" style={{width:30,height:30,left:d.includes("left")?props.offset("left"):d.includes("right")?undefined:"50%",right:d.includes("right")?props.offset("right"):undefined,top:d.includes("top")?props.offset("top"):d.includes("bottom")?undefined:"50%",bottom:d.includes("bottom")?props.offset("bottom"):undefined,marginLeft:d==="top"||d==="bottom"?-15:0,marginTop:d==="left"||d==="right"?-15:0}}
  testID={"resize-"+props.direction} onMouseEnter={()=>animate(1)} onMouseLeave={()=>animate(0)} onTouchStart={event=>props.start(event,props.direction)}>
  <Canvas style={{width:30,height:30,pointerEvents:"none"}} draw={context=>{
   context.beginPath();
   resizePoints(props.direction,progress()).split(" ").forEach((point,index)=>{
    const [x,y]=point.split(",").map(Number);
    if(index===0)context.moveTo(x+15,y+15);else context.lineTo(x+15,y+15);
   });
   context.closePath();context.fillStyle=theme()["layout-handle-bg"];context.fill();context.strokeStyle=theme()["layout-accent"];context.lineWidth=1;context.lineJoin="round";context.stroke();
  }}/>
 </View>;
}
function Dimension(props:{direction:string;box:PanelLayout;area:{width:number;height:number};width:boolean;visible:boolean;activate:(start:()=>void)=>void;size:number;limit:number;label:string;save:(pixels:number)=>void}){
 const editing=signal(false),value=signal("");
 function begin(){value.set(String(Math.round(props.size)));editing.set(true);}
 props.activate(begin);
 function submit(){
  if(!editing())return;
  editing.set(false);
  if(/^\d+$/.test(value())&&+value()>0)props.save(Math.min(+value(),props.limit));
 }
 function position(){
  const {box,area,direction,width}=props;
  const corner=/left|right/.test(direction)&&/top|bottom/.test(direction);
  const x=width?(editing()||direction.includes("right")?box.width*area.width-32:32):editing()?box.width*area.width:corner?(direction.includes("left")?0:box.width*area.width):box.width*area.width/2;
  const y=!width?(editing()||direction.includes("bottom")?box.height*area.height-25:25):editing()?box.height*area.height:corner?(direction.includes("top")?0:box.height*area.height):box.height*area.height/2;
  return {left:Math.max(28-box.x*area.width,Math.min(x,(1-box.x)*area.width-28))-(editing()?25:17),top:Math.max(14-box.y*area.height,Math.min(y,(1-box.y)*area.height-14))-9};
 }
 return <View class="absolute items-center justify-center" onKeyDown={event=>{if(event.key==="Escape"&&!event.isComposing)editing.set(false);}} style={{opacity:editing()||props.visible?1:0,pointerEvents:editing()||props.visible?"auto":"none",...position(),minWidth:34,height:18,borderRadius:99,paddingHorizontal:5,backgroundColor:editing()?theme().surface:theme()["layout-accent"],borderColor:theme()["layout-accent"],borderWidth:1}}>
  {editing()?<Input variant="borderless" ref={node=>requestAnimationFrame(()=>node?.focus())} value={value()} accessibilityLabel={props.label} onChange={event=>value.set(event.value)} onSubmit={submit} onBlur={submit}
   style={{width:38,height:16,fontSize:11,color:theme().text}}/>:
   <View focusable={props.visible} role="button" accessibilityLabel={props.label} onPress={begin}><Text style={{fontSize:12,fontWeight:600,color:theme()["accent-contrast"]}}>{Math.round(props.size)}</Text></View>}
 </View>;
}
const closing=new Map<string,Promise<void>>();
const inFlight=new Map<string,Promise<void>>();
const releasing=openingQueue();
const identity=(workspaceId:string,panelId:string)=>workspaceId+"/"+panelId;
let allocated=0;
function release(surface:Surface){
 const id=identity(surface.workspaceId!,surface.panelId!);
 const done=new Promise<void>(resolve=>releasing(async()=>{
  try{await invoke("platform.views.close",{surfaceId:surface.surfaceId});}
  catch{}
  finally{allocated--;closing.delete(id);resolve();}
 }));
 closing.set(id,done);
 return done;
}
export const pageSize=8;
export function Board(props:BoardProps){
 const zh=()=>props.locale==="zh";
 const t=(key:string,args?:readonly(string|number)[])=>translate(props.locale,"workbench."+key,args);
 const workspaceId=props.workspaceId,context=props.current.context;
 const showing=computed(()=>props.visible||props.entering);
 const headers=computed(()=>props.current.preferences.panelHeadersVisible);
 const membership=()=>props.current.panels.filter(member=>member.workspaceId===workspaceId);
 const page=signal(0),pages=()=>Math.ceil(membership().length/pageSize);
 const currentPage=()=>Math.min(page(),Math.max(0,pages()-1));
 async function turn(index:number){
  if(pending()||dragging||index<0||index>=pages())return;
  if(await leaveViews(surfaces.slice()))page.set(index);
 }
 const interactive=computed(()=>props.visible&&!props.edit);
 let members=membership().slice(0,pageSize);
 const pool=Array.from({length:pageSize},()=>signal<Panel|undefined>(undefined));
 const rendered=pool.map(slot=>computed(()=>{
  const panel=slot();
  return panel&&untracked(()=>panelView(panel));
 }));
 const slots=new Map<string,Signal<Panel|undefined>>();
 function reserve(id:string){
  const used=new Set(slots.values()),slot=pool.find(row=>!used.has(row));
  if(!slot)throw Error("view_unavailable");
  slots.set(id,slot);
  return slot;
 }
 const key=(member:Member)=>panelKey(member,props.plugins);
 const geometryMirror=(member:Member)=>panelGeometry(member,context,props.plugins);
 const panels=signal<Panel[]>([]),chosen=signal(""),snap=signal(true),pending=signal(false);
 const guides=signal<LayoutUpdate|null>(null),size=signal({width:1,height:1}),epoch=signal(0);
 const history=layoutJournal<Layouts>();
 const landing=signal<{box:PanelLayout;swap:boolean}|null>(null);
 let dragging:Panel|undefined,canvas:ViewRef,cancelDrag:(()=>void)|undefined;
 function reflow(){
  const boxes=arrange(panels().map(panel=>panel.saved))!;
  batch(()=>panels().forEach((panel,index)=>panel.box.set(boxes[index])));
 }
 function resetHistory(){
  cancelDrag?.();
  history.clear();epoch.set(epoch()+1);
 }
 const surfaces:Surface[]=[];
 const pickerOpen=()=>layerOpen("panel-palette");
 effect(()=>{
  if(!props.edit){chosen.set("");return;}
  requestAnimationFrame(()=>{if(active&&props.edit&&!pickerOpen())launcher?.focus();});
 });
 let active=true,launcher:ViewRef;
 let viewEpoch=0,frame=0,priority="",framed=false;
 let controller=new AbortController();
 let geometryReady=false;
 const opening=new Map<Panel,symbol>();
 const arrivals=new Map<Panel,Surface>();
 const valid=(ticket:number,access:number)=>active&&showing()&&ticket===viewEpoch&&props.current.context===context&&authorization()===access;
 function retire(panel:Panel){
  const surface=panel.surface();
  if(!surface)return;
  panel.surface.set(undefined);
  surfaces.splice(surfaces.indexOf(surface),1);
  void release(surface);
 }
 function stop(){
  viewEpoch++;
  controller.abort();
  cancelAnimationFrame(frame);frame=0;priority="";
  for(const surface of arrivals.values())void release(surface);
  arrivals.clear();opening.clear();
 }
 cleanup(()=>{
  active=false;stop();
  for(const surface of surfaces)void release(surface);
 });
 function finish(panel:Panel,phase:Phase){
  panel.phase.set(phase);
  if(panels().every(row=>row.phase()!=="loading"))props.mounted();
 }
 function observe(panel:Panel,surface:Surface){
  const signal=controller.signal;
  void whenReady<Phase>(()=>accessDenied(surface)?"disabled":contentReady(surface)?"ready":undefined,signal).then(phase=>{
   if(!signal.aborted&&panel.surface()===surface)finish(panel,phase);
  }).catch(()=>{
   if(!signal.aborted&&panel.surface()===surface){cancelViewReads(surface);finish(panel,"failed");}
  });
 }
 async function retry(panel:Panel){
  if(!props.visible||panel.phase()!=="failed")return;
  const surface=panel.surface();
  if(surface){
   const ticket=viewEpoch;
   if(!canSwitchView(surface)&&!await leaveViews([surface]))return;
   if(!props.visible||ticket!==viewEpoch||surface!==panel.surface()||protectedView(surface))return;
  }
  retire(panel);
  panel.phase.set("loading");promote(panel.panelId);
 }
 function promote(panelId:string){
  if(!props.visible)return;
  priority=panelId;schedule();
 }
 function schedule(){
  if(!active||frame||!props.visible||!geometryReady)return;
  frame=requestAnimationFrame(()=>{
   frame=0;
   if(!active||!props.visible)return;
   const order=readingOrder(panels().map(row=>({panelId:row.panelId,geometry:row.box(),row})),size().height);
   const first=order.findIndex(item=>item.panelId===priority);
   if(first>0)order.unshift(...order.splice(first,1));
   const mount=order.find(item=>arrivals.has(item.row))?.row;
   if(mount){
    const surface=arrivals.get(mount)!;
    arrivals.delete(mount);
    surfaces.push(surface);mount.surface.set(surface);
    observe(mount,surface);
   }
   const next=order.find(({row})=>!row.surface()&&row.phase()==="loading"&&!opening.has(row)&&!arrivals.has(row))?.row;
   if(next&&opening.size<3){
    if(next.panelId===priority)priority="";
    const attempt=Symbol();
    opening.set(next,attempt);
    void open(next,attempt,viewEpoch,authorization(),controller.signal);
    schedule();
   }else if(arrivals.size)schedule();
  });
 }
 async function open(panel:Panel,attempt:symbol,ticket:number,access:number,signal:AbortSignal){
  const panelId=panel.panelId,id=identity(workspaceId,panelId);
  const current=()=>valid(ticket,access)&&props.visible&&opening.get(panel)===attempt;
  const expire=()=>{if(current()){opening.delete(panel);finish(panel,"failed");schedule();}};
  const timeout=setTimeout(expire,4500);
  const clear=()=>clearTimeout(timeout);
  signal.addEventListener("abort",clear);
  try{
   const previous=inFlight.get(id);
   if(previous)await previous.catch(()=>{});
   if(closing.has(id))await closing.get(id);
   while(current()&&allocated>=16&&closing.size)await Promise.race(closing.values());
   if(!current())return;
   if(allocated>=16)throw Error("view_unavailable");
   allocated++;
   const request=invoke<Surface>("platform.views.open",{key:panel.moduleKey,viewKey:panel.viewKey,workspaceId,panelId,mount:"desktop",dialogs:true}).then(mounted=>{
    if(!current()){void release(mounted);return;}
    if(!mounted.trustedBuiltin||!hasView(panel)){void release(mounted);finish(panel,"disabled");}
    else arrivals.set(panel,mounted);
   },reason=>{allocated--;throw reason;});
   inFlight.set(id,request);
   try{await request;}finally{if(inFlight.get(id)===request)inFlight.delete(id);}
  }catch(reason){
   if(current()){panel.failure=reason;finish(panel,"failed");}
  }finally{
   clear();signal.removeEventListener("abort",clear);
   if(current()){opening.delete(panel);schedule();}
  }
 }
 function prune(next:Member[]){
  const ids=new Set(next.map(key));
  for(const [id,slot] of slots){
   if(ids.has(id))continue;
   const removed=slot();
   if(removed)retire(removed);
   slot.set(undefined);slots.delete(id);
  }
 }
 function begin(next:Member[]){
  stop();
  controller=new AbortController();
  const ticket=viewEpoch,access=authorization();
  geometryReady=false;
  if(next.length!==members.length||next.some((member,index)=>key(member)!==key(members[index]))){resetHistory();chosen.set("");}
  members=next;
  const cached=peekLayouts(workspaceId,context,next,props.plugins);
  batch(()=>{
   prune(next);
   const rows=next.map((member,index)=>{
    const id=key(member),retained=slots.get(id)?.();
    if(retained){
     const surface=retained.surface();
     if(surface&&!confirmViewAccess(surface))retained.phase.set("loading");
     return retained;
    }
    const plugin=props.plugins.find(row=>row.key===member.moduleKey),view=plugin?.views.find(row=>row.key===member.viewKey);
    const shot=cached[index],layout=panelInitialLayout(index,shot?.layout??null,view);
    const row:Panel={...member,plugin,view,state:shot?.layoutState??"",saved:layout,box:signal(layout),surface:signal<Surface>(),phase:signal<Phase>(view&&plugin?.enabled?"loading":"disabled")};
    reserve(id).set(row);
    return row;
   });
   if(rows.length!==panels().length||rows.some((row,index)=>row!==panels()[index])){
    panels.set(rows);reflow();
   }
  });
  framed=true;
  if(panels().every(panel=>panel.phase()!=="loading"))props.mounted();
  if(!next.length){geometryReady=true;return;}
  const start=()=>{
   if(!valid(ticket,access))return;
   geometryReady=true;
   for(const row of panels()){
    const mounted=row.surface();
    if(mounted&&row.phase()==="loading")observe(row,mounted);
   }
   schedule();
  };
  if(panels().every(row=>row.state)){start();return;}
  void readLayouts(workspaceId,context,next,props.plugins,()=>valid(ticket,access),controller.signal).then(values=>{
   if(!valid(ticket,access))return;
   panels().forEach((row,index)=>{if(!row.state&&values[index].layoutState)adopt(row,values[index]);});
   reflow();start();
  }).catch(()=>{if(valid(ticket,access))start();});
 }
 const generation=computed(()=>{
  const start=currentPage()*pageSize;
  return JSON.stringify([props.current.context,authorization(),membership().slice(start,start+pageSize).map(key)]);
 });
 effect(()=>{
  const shown=showing();
  generation();
  untracked(()=>{
   const start=currentPage()*pageSize,next=membership().slice(start,start+pageSize);
   if(!shown){
    stop();prune(next);
    for(const panel of panels()){
     const surface=panel.surface();
     if(surface&&panel.phase()==="loading"&&canSwitchView(surface)&&!protectedView(surface))retire(panel);
    }
    return;
   }
   begin(next);
  });
 });
 effect(()=>{if(props.visible)untracked(schedule);});
 const snapshot=():Layouts=>Object.fromEntries(panels().map(panel=>[panel.panelId,panel.box()]));
 function adopt(panel:Panel,actual:Snapshot){
  if(!active||!panels().includes(panel))return;
  const layout=panelInitialLayout(members.findIndex(member=>member.panelId===panel.panelId),actual.layout,panel.view);
  panel.state=actual.layoutState;
  geometryMirror(panel).save(actual);
  panel.saved=layout;
 }
 async function persist(next:Layouts,created?:{panelId:string;layoutState:string}){
  const boxes=Object.values(next);
  if(boxes.some((box,i)=>boxes.slice(i+1).some(other=>overlaps(box,other))))throw Error("conflict");
  const changed=panels().filter(panel=>!panel.box().locked&&next[panel.panelId]&&!sameGeometry(next[panel.panelId],panel.saved));
  const updates=changed.map(panel=>({panelId:panel.panelId,layoutState:panel.state,...geometry(next[panel.panelId])}));
  if(created)updates.push({...created,...geometry(next[created.panelId])});
  if(!updates.length)return;
  const states=await invoke<Record<string,string>>("platform.workspaces.layout.batch",{workspaceId,context,updates,complete:false});
  if(updates.some(panel=>!states?.[panel.panelId]))throw Error("unknown");
  batch(()=>{
   for(const panel of changed)adopt(panel,{layoutState:states[panel.panelId],layout:{...panel.box(),...geometry(next[panel.panelId])}});
   reflow();
  });
 }
 async function save(job:()=>Promise<void>){
  if(pending()||dragging)return;
  pending.set(true);
  try{await job();epoch.set(epoch()+1);}
  catch(reason){
   await Promise.allSettled(panels().map(async panel=>{
    const actual=await invoke<Snapshot>("platform.workspaces.layout.read",{workspaceId,panelId:panel.panelId});
    adopt(panel,actual);
   }));
   resetHistory();reflow();
   throw reason;
  }finally{pending.set(false);}
 }
 const apply=(patch:Layouts)=>save(async()=>{
  const before=snapshot();
  if(Object.keys(patch).some(id=>before[id]&&!sameGeometry(before[id],patch[id])))await history.apply(before,{...before,...patch},persist);
 });
 const changeBox=(panel:Panel,box:PanelLayout)=>apply({[panel.panelId]:box});
 const replay=(redo:boolean)=>save(()=>history.replay(snapshot(),redo,persist));
 async function write(panel:Panel,layout:PanelLayout){
  const updated=await invoke<Snapshot>("platform.workspaces.layout.write",{context,workspaceId,panelId:panel.panelId,layoutState:panel.state,layout:{...layout,zIndex:0}});
  adopt(panel,updated);resetHistory();reflow();
 }
 async function add(plugin:Plugin,view:Declaration,drop?:{x:number;y:number},copy?:PanelLayout,navigating=false,valid?:()=>boolean){
  if(!permits(plugin,view,membership())||pending()||dragging||panels().length!==members.length)return;
  const base=copy?duplicateLayout(copy):initialLayout(members.length,view.preferredWidth,view.preferredHeight);
  const destinationPage=Math.floor(membership().length/pageSize);
  const addingPage=currentPage()!==destinationPage;
  if(addingPage&&navigating&&!await leaveViews(surfaces.slice()))throw Error("cancelled");
  const prior=addingPage?[]:panels();
  const boxes=arrange([...prior.map(panel=>panel.box()),drop?placedLayout(base,drop):base],true);
  if(!boxes)return void feedback.show(zh()?"画布空间不足，请先解锁组件":"Unlock panels to make room",{tone:"warning"});
  const panelId=await allocate();
  if(valid){
   if(!valid())throw Error("view_unavailable");
   if(membership().some(row=>row.moduleKey===plugin.key&&row.viewKey===view.key))return;
   if(!permits(plugin,view,membership()))throw Error("view_unavailable");
  }
  await props.change({workspaceId,panelId,action:"createPanel",moduleKey:plugin.key,viewKey:view.key},async()=>{
  const status=await invoke<Snapshot>("platform.workspaces.layout.read",{workspaceId,panelId});
  if(!status.layout){
   const layout=boxes[prior.length];
   if(prior.some((panel,index)=>!sameGeometry(panel.box(),boxes[index]))){
    const next:Layouts={[panelId]:layout};
    prior.forEach((panel,index)=>next[panel.panelId]=boxes[index]);
    await persist(next,{panelId,layoutState:status.layoutState});
   }else await invoke("platform.workspaces.layout.write",{workspaceId,panelId,context,layoutState:status.layoutState,layout:{...layout,zIndex:0}});
  }
  if(addingPage)page.set(destinationPage);
  },navigating&&!addingPage?async member=>{
   if(!active)return;
   begin([...members,member]);
  }:undefined,valid);
 }
 async function locate(target:Destination,valid?:()=>boolean,existing=false){
  const current=valid?()=>active&&props.visible&&valid():undefined;
  if(current&&!current())throw Error("view_unavailable");
  if(!active||!hasView(target))throw Error("view_unavailable");
  const plugin=props.plugins.find(row=>row.key===target.moduleKey&&row.trustedBuiltin&&row.enabled);
  const view=plugin?.views.find(row=>row.key===target.viewKey&&row.hosts.includes("desktopCanvas"));
  if(!plugin||!view)throw Error("view_unavailable");
  const index=membership().findIndex(row=>row.moduleKey===plugin.key&&row.viewKey===view.key);
  if(index>=0&&Math.floor(index/pageSize)!==currentPage())await turn(Math.floor(index/pageSize));
  if(index<0){
   if(existing||!permits(plugin,view,membership()))throw Error("view_unavailable");
   await add(plugin,view,undefined,undefined,true,current);
  }
  if(current&&!current())throw Error("view_unavailable");
  const member=membership().find(row=>row.moduleKey===plugin.key&&row.viewKey===view.key);
  if(!member||!props.visible)throw Error("view_unavailable");
  promote(member.panelId);
  return deliverTo(target,workspaceId,current,member.panelId,controller.signal);
 }
 const reach:Reach=target=>locate(target);
 props.attach({reach,reachNotice:locate,frameReady:()=>framed,panelReady:id=>panels().some(panel=>panel.panelId===id&&panel.phase()==="ready"),
  canSwitch:()=>!pending()&&!dragging&&surfaces.every(canSwitchView),protected:()=>pending()||surfaces.some(protectedView),leave:()=>leaveViews(surfaces.slice())});
 function picker(){
  if(!props.edit){chosen.set("");props.setEdit(true);}
  presentPicker(props.locale,props.top,membership(),add,launcher,props.plugins,canvas);
 }
 function tile(){
  const list=panels();
  if(list.some(panel=>panel.box().locked))return feedback.show(zh()?"请先解锁组件":"Unlock panels first",{tone:"warning"});
  const placements=tilePanels(list.map(panel=>({panelId:panel.panelId,geometry:panel.box()})),size());
  if(!placements)return feedback.show(zh()?"画布空间不足":"Not enough space",{tone:"warning"});
  const boxes=snapshot();
  for(const row of placements)boxes[row.panelId]={...boxes[row.panelId],...row.geometry};
  return apply(boxes);
 }
 const clear=()=>confirmAction(props.locale,t("removeAllPanelsFromPluginsAndTheirData",[props.current.workspaces.find(row=>row.id===workspaceId)?.name??"",membership().length]),t("clearWorkbench"),()=>props.change({workspaceId,action:"clearPanels"}));
 const menu=():Item[]=>[{label:props.edit?(zh()?"完成编辑":"Done"):t("editWorkbench"),press:()=>{chosen.set("");props.setEdit(!props.edit);}},{label:zh()?"工作台设置":"Workbench settings",press:props.settings}];
 function panelView(panel:Panel){
  const preview=signal<PanelLayout>();
  const box=computed(()=>preview()??panel.box());
  const selected=()=>chosen()===panel.panelId;
  let editWidth:(()=>void)|undefined,editHeight:(()=>void)|undefined;
  const unlocked=computed(()=>!box().locked),pointerMask=signal(false),feedbackDirection=signal("");
  let hideTimer:ReturnType<typeof setTimeout>;
  cleanup(()=>clearTimeout(hideTimer));
  const flush=()=>panels().length===1&&full(box());
  const inset=()=>flush()?0:4;
  const offset=(side:"left"|"right"|"top"|"bottom")=>{
   const {x,y,width,height}=box();
   const space={left:x*size().width,right:(1-x-width)*size().width,top:y*size().height,bottom:(1-y-height)*size().height};
   return Math.max(-space[side],inset()-15);
  };
  const width=()=>size().width*box().width,height=()=>size().height*box().height;
  const snapping=computed(()=>({area:size(),siblings:panels().filter(row=>row!==panel).map(row=>row.box())}));
  let drag:{id:number;initial:PanelLayout;x:number;y:number;grabX:number;grabY:number;direction?:ResizeDirection;releaseEscape:()=>void}|undefined,origin:ViewRef;
  let pointer:GestureResponderEvent|undefined,frame:number|undefined;
  const session=dragSession<Layouts>(apply);
  function start(event:GestureResponderEvent,direction?:ResizeDirection){
   if(dragging||pending()||panels().length!==members.length)return;
   event.stopPropagation();if(!selected())chosen.set(panel.panelId);
   pointerMask.set(true);origin?.focus();
   if(box().locked)return;
   clearTimeout(hideTimer);feedbackDirection.set(direction?.toLowerCase()??"");
   dragging=panel;cancelDrag=()=>end();
   const releaseEscape=keymap.bind("escape",()=>end(),{when:"always",overFocused:true,repeat:false});
   drag={id:event.identifier,initial:panel.box(),x:event.pageX,y:event.pageY,grabX:event.locationX+inset(),grabY:event.locationY+inset(),direction,releaseEscape};
  }
  function project(event:GestureResponderEvent){
   if(!drag||event.identifier!==drag.id)return;
   const {area,siblings}=snapping();
   const dx=(event.pageX-drag.x)/area.width,dy=(event.pageY-drag.y)/area.height;
   const next:LayoutUpdate=!dx&&!dy?{layout:drag.initial}:drag.direction?resizeLayout(drag.initial,drag.direction,dx,dy,siblings,snap(),event.modifiers.shift):moveLayout(drag.initial,dx,dy,siblings,snap());
   if(!drag.direction&&(dx||dy)){
    const x=drag.initial.x+drag.grabX/area.width+dx,y=drag.initial.y+drag.grabY/area.height+dy;
    const target=panels().find(row=>{
     const cell=row.box();
     return row!==panel&&!cell.locked&&Math.abs(x-cell.x-cell.width/2)<cell.width*.36&&Math.abs(y-cell.y-cell.height/2)<cell.height*.36;
    });
    if(target){
     const destination={...drag.initial,...geometry(target.box())};
     session.preview({[panel.panelId]:destination,[target.panelId]:{...target.box(),...geometry(drag.initial)}});
     guides.set(null);
     landing.set({box:destination,swap:true});
     return;
    }
    landing.set({box:next.layout,swap:false});
   }else landing.set(null);
   session.preview({[panel.panelId]:next.layout});
   const previous=guides();
   if(previous?.horizontalGuide!==next.horizontalGuide||previous?.verticalGuide!==next.verticalGuide)guides.set(next);
   if(drag.direction&&!sameGeometry(next.layout,box()))preview.set(next.layout);
  }
  function move(event:GestureResponderEvent){
   if(!drag||event.identifier!==drag.id)return;
   pointer=event;
   if(frame!==undefined)return;
   frame=requestAnimationFrame(()=>{
    frame=undefined;
    if(pointer)project(pointer);
    pointer=undefined;
   });
  }
  function end(event?:GestureResponderEvent){
   if(!drag||event&&event.identifier!==drag.id)return;
   drag.releaseEscape();
   cancelAnimationFrame(frame);frame=undefined;pointer=undefined;
   if(event)project(event);
   const commit=event&&!sameGeometry(drag.initial,landing()?.box??box());
   cancelDrag=undefined;dragging=undefined;drag=undefined;guides.set(null);landing.set(null);
   hideTimer=setTimeout(()=>feedbackDirection.set(""),1300);
   if(!commit){session.cancel();preview.set(undefined);return;}
   run(session.release().finally(()=>preview.set(undefined)));
  }
  effect(()=>{if(!props.edit||!showing()||!selected())end();});
  cleanup(()=>{
   if(!drag)return;
   drag.releaseEscape();
   cancelAnimationFrame(frame);cancelDrag=undefined;dragging=undefined;drag=undefined;guides.set(null);landing.set(null);
  });
  const adjust=(horizontal:boolean,pixels:number)=>run(()=>changeBox(panel,resizeLayout(box(),horizontal?"right":"bottom",horizontal?(pixels-width())/size().width:0,horizontal?0:(pixels-height())/size().height,snapping().siblings,false).layout));
  const remove=()=>confirmAction(props.locale,zh()?"移除此组件，保留插件和业务数据。":"Remove this component and keep its data?",zh()?"移除":"Remove",()=>props.change({action:"removePanel",panelId:panel.panelId,workspaceId}),origin);
  const actions=():Item[]=>{
   return [
    {label:t("fillWorkspace"),disabled:members.length!==1||pending()||box().locked,press:()=>changeBox(panel,{...box(),x:0,y:0,width:1,height:1})},
    {label:t("duplicatePanel"),disabled:pending()||!panel.plugin||!panel.view||!permits(panel.plugin,panel.view,membership()),press:()=>add(panel.plugin!,panel.view!,undefined,box())},
    {label:t(box().locked?"unlockPanel":"lockPanel"),disabled:pending(),press:()=>save(()=>write(panel,{...box(),locked:!box().locked}))},
    {label:t("removePanel"),disabled:pending(),press:remove}
   ];
  };
  const content=computed(()=>{
   const initial=panel.surface();
   return initial&&untracked(()=><PluginView initial={initial} assistant={props.assistant} locale={props.locale} components={picker} titlebar={props.top} reach={reach} visible={props.visible} active={interactive()} panelHeadersVisible={headers()} workspaceMenu={menu}/>);
  });
  return <View testID={"panel-frame-"+panel.panelId} class="absolute" onCompositionChange={event=>{const surface=panel.surface();if(surface)composition(surface,event.composing);}} focusable ref={node=>{if(!props.edit)origin=node;}} style={{left:box().x*size().width,top:box().y*size().height,width:width(),height:height(),padding:flush()?0:4}}
   onContextMenu={event=>{if(drag){end();return;}if(props.edit)chosen.set(panel.panelId);contextMenu("panel",event.pagePosition,props.edit?actions():[],menu(),props.locale,origin);}}>
   <View class="flex-1" style={{borderRadius:flush()?0:8,borderWidth:flush()?0:1,borderColor:theme()["panel-border"],backgroundColor:theme()["panel-bg"],boxShadow:flush()?undefined:theme()["panel-shadow"],overflow:"hidden"}}>
    {headers()&&<View class="justify-center" style={{height:36,borderBottomWidth:1,borderColor:theme()["border-soft"],paddingHorizontal:16}}>
     <Text style={{numberOfLines:1,textOverflow:"ellipsis",fontSize:13,color:theme().text,fontWeight:600}}>{panel.view?.title[props.locale]??panel.plugin?.name[props.locale]??t("unavailablePanel")}</Text>
    </View>}
    <View class="flex-1">
     <View class="absolute" accessibilityElementsHidden={panel.phase()!=="ready"} style={{left:0,right:0,top:0,bottom:0,opacity:panel.phase()==="ready"?1:0,pointerEvents:panel.phase()==="ready"?"auto":"none"}}>
      {content()}
     </View>
     {panel.phase()==="loading"&&<View testID={"panel-skeleton-"+panel.panelId} class="absolute justify-center" role="button" focusable={props.visible} accessibilityLabel={(panel.view?.title[props.locale]??"")+(zh()?" 加载中":" Loading")} focusVisibleStyle={ring()}
      onPress={()=>promote(panel.panelId)} onFocus={()=>promote(panel.panelId)}
      style={{left:0,right:0,top:0,bottom:0,paddingHorizontal:22,gap:12,backgroundColor:theme()["panel-bg"]}}>
      <View style={{height:12,width:"38%",borderRadius:6,backgroundColor:theme().border}}/>
      <View style={{height:9,width:"81%",borderRadius:5,backgroundColor:theme()["border-soft"]}}/>
      <View style={{height:9,width:"63%",borderRadius:5,backgroundColor:theme()["border-soft"]}}/>
     </View>}
     {panel.phase()==="failed"&&<View class="absolute items-center justify-center" style={{top:0,left:0,right:0,bottom:0,paddingHorizontal:12,backgroundColor:theme()["panel-bg"]}}>
      <Text role="status" style={{color:theme()["text-secondary"],textAlign:"center",fontSize:13}}>{panelOpenFailure(props.locale,panel.view?.title[props.locale]??"",panel.failure)}</Text>
      <View role="button" focusable testID={"panel-retry-"+panel.panelId} onPress={()=>run(retry(panel))} focusVisibleStyle={ring()} style={{padding:12}}>
       <Text style={{color:theme().accent,fontSize:14}}>{zh()?"重试":"Retry"}</Text>
      </View>
     </View>}
     {panel.phase()==="disabled"&&<Text role="status" style={{marginTop:14,textAlign:"center",fontSize:14,color:theme()["text-secondary"]}}>{t("theComponentIsUnavailable")}</Text>}
    </View>
   </View>
   {props.edit&&<View class="absolute items-center justify-center" style={{top:0,left:0,right:0,bottom:0}} onTouchMove={move} onTouchEnd={end} onTouchCancel={()=>end()}>
    <View testID="layout-mask" class="absolute" focusVisibleStyle={pointerMask()?{outlineWidth:0}:{...ring(),outlineColor:theme()["focus-color"],outlineOffset:-4}} style={{top:inset(),left:inset(),right:inset(),bottom:inset(),backgroundColor:theme()["layout-mask-bg"]}} focusable ref={node=>origin=node}
     onBlur={()=>pointerMask.set(false)} onFocus={()=>chosen.set(panel.panelId)} onPress={()=>chosen.set(panel.panelId)} onTouchStart={event=>start(event)} captureKeys={["ArrowLeft","ArrowRight","ArrowUp","ArrowDown","Escape","Enter"]}
     onKeyDown={event=>{
      if(event.key==="Escape"){end();chosen.set("");return;}
      pointerMask.set(false);
      if(event.key==="Enter"&&!box().locked){chosen.set(panel.panelId);feedbackDirection.set("bottomright");requestAnimationFrame(()=>event.modifiers.shift?editHeight?.():editWidth?.());return;}
      if(box().locked||!selected()||!event.key.startsWith("Arrow"))return;
      const step=event.modifiers.shift?10:1;
      const dx=event.key==="ArrowLeft"?-step:event.key==="ArrowRight"?step:0,dy=event.key==="ArrowUp"?-step:event.key==="ArrowDown"?step:0;
      run(()=>changeBox(panel,moveLayout(box(),dx/size().width,dy/size().height,snapping().siblings,false).layout));
     }}/>
    {selected()&&<>
     <Canvas style={{position:"absolute",left:inset(),top:inset(),width:width()-2*inset(),height:height()-2*inset(),pointerEvents:"none"}} draw={(context,bounds)=>{
      context.setLineDash([4,3]);context.strokeStyle=theme()["layout-accent"];context.lineWidth=1;context.strokeRect(.5,.5,bounds.width-1,bounds.height-1);
     }}/>
     <View class="flex-row" style={{gap:4,padding:4,borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["menu-bg"],boxShadow:theme()["menu-shadow"]}}>
      <Button variant="icon" label={box().locked?(zh()?"解锁组件":"Unlock"):(zh()?"锁定组件":"Lock")} icon={box().locked?"reeflat-lock":"reeflat-unlock"} press={()=>save(()=>write(panel,{...box(),locked:!box().locked}))}/>
      <Button variant="icon" label={zh()?"移除组件":"Remove"} icon="reeflat-delete" press={remove}/>
     </View>
     {unlocked()&&<>
      {resizeDirections.map(direction=><ResizeHandle direction={direction} offset={offset} start={start}/>)}
      <Dimension direction={feedbackDirection()} box={box()} area={size()} activate={begin=>editWidth=begin} visible={/left|right/.test(feedbackDirection())} width={true} size={width()} limit={size().width} label={zh()?"组件宽度":"Width"} save={pixels=>adjust(true,pixels)}/>
      <Dimension direction={feedbackDirection()} box={box()} area={size()} activate={begin=>editHeight=begin} visible={/top|bottom/.test(feedbackDirection())} width={false} size={height()} limit={size().height} label={zh()?"组件高度":"Height"} save={pixels=>adjust(false,pixels)}/>
     </>}
    </>}
   </View>}
  </View>;
 }
 function destination(){
  const place=landing();
  if(!place)return;
  const {x,y,width,height}=place.box;
  return <View testID="canvas-destination" class="absolute items-center justify-center" style={{pointerEvents:"none",left:x*size().width,top:y*size().height,width:width*size().width,height:height*size().height,
   borderRadius:parseFloat(theme()["menu-radius"]),borderWidth:2,borderColor:theme()["layout-accent"],backgroundColor:theme()["layout-mask-bg"]}}>
   <View style={{paddingHorizontal:12,paddingVertical:6,borderRadius:parseFloat(theme().radius),backgroundColor:theme()["layout-accent"]}}>
    <Text style={{fontWeight:600,color:theme()["accent-contrast"]}}>{place.swap?(zh()?"互换位置":"Swap positions"):(zh()?"移到这里":"Move here")}</Text>
   </View>
  </View>;
 }
 return <View ref={node=>canvas=node} class="flex-1" style={{backgroundColor:theme().canvas}} onLayout={event=>{
  const next=event.bounds.size;
  if(next.width>0&&next.height>0&&(next.width!==size().width||next.height!==size().height)){cancelDrag?.();size.set(next);}
 }}>
  <View class="absolute" style={{left:0,top:0,bottom:0,right:0}} onPress={()=>chosen.set("")} onContextMenu={event=>contextMenu("canvas",event.pagePosition,[],menu(),props.locale)}/>
  {rendered.map(cell=>cell())}
  {destination()}
  {pages()>1&&<View class="absolute flex-row items-center" style={{right:8,top:8,backgroundColor:theme().surface,borderRadius:parseFloat(theme().radius)}}>
   <Button variant="icon" icon="reeflat-chevron-left" label={zh()?"上一页":"Previous page"} disabled={!currentPage()} press={()=>turn(currentPage()-1)}/>
   <Text style={{color:theme().text}}>{currentPage()+1} / {pages()}</Text>
   <Button variant="icon" icon="reeflat-chevron-right" label={zh()?"下一页":"Next page"} disabled={currentPage()+1>=pages()} press={()=>turn(currentPage()+1)}/>
  </View>}
  {guides()?.verticalGuide!==undefined&&<View class="absolute" style={{left:guides()!.verticalGuide!*size().width,width:1,top:0,bottom:0,backgroundColor:theme().accent}}/>}
  {guides()?.horizontalGuide!==undefined&&<View class="absolute" style={{top:guides()!.horizontalGuide!*size().height,height:1,left:0,right:0,backgroundColor:theme().accent}}/>}
  {props.edit&&<>
   <View class="absolute" style={{top:16,left:size().width/2-55}}>
    <Button label={zh()?"添加组件":"Add components"} icon="reeflat-puzzle" size={20} variant="primary" bind={node=>launcher=node} press={picker}/>
   </View>
   <View class="absolute flex-row items-center" style={{bottom:16,left:Math.max(0,size().width/2-136),padding:4,gap:4,borderRadius:10,borderWidth:1,borderColor:theme().border,backgroundColor:theme()["menu-bg"],boxShadow:theme()["menu-shadow"]}}>
    <Button variant="icon" icon="reeflat-undo" label={zh()?"撤销布局":"Undo"} disabled={(epoch(),!history.canUndo())||pending()} press={()=>replay(false)}/>
    <Button variant="icon" icon="reeflat-redo" label={zh()?"重做布局":"Redo"} disabled={(epoch(),!history.canRedo())||pending()} press={()=>replay(true)}/>
    <Button medium height={40} label={zh()?"完成编辑":"Done"} press={()=>{chosen.set("");props.setEdit(false);}}/>
    <Button variant="icon" icon="reeflat-grid-3x3" label={zh()?"智能布局":"Tile"} disabled={pending()||pickerOpen()||!panels().length} press={tile}/>
    <Button variant="icon" icon="reeflat-magnet" label={zh()?"磁吸":"Snap"} selected={snap()} press={()=>snap.set(!snap())}/>
    <Button variant="icon" icon="reeflat-delete" label={t("clearWorkbench")} disabled={!members.length} press={clear}/>
   </View>
  </>}
 </View>;
}
