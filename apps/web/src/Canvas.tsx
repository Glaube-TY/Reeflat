import {translate} from '../../../packages/i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import {useEffect,useLayoutEffect,useRef,useState,useId,type ReactNode,type PointerEvent as ReactPointerEvent,type KeyboardEvent as ReactKeyboardEvent} from 'react';
import {nativeInvoke} from './native';
import {createPortal} from 'react-dom';
import {geometry,sameGeometry,moveLayout,resizeLayout,minimum,type Geometry,type LayoutUpdate,type PanelLayout,type ResizeDirection} from './layout';
import {ResizeHandles} from './ResizeHandles';
import type {PanelEntry} from './PluginManager';
import type {MenuState} from '../../../sdk/plugin/menu-react';
export type {PanelLayout} from './layout';
export interface LayoutSnapshot {workspaceId:string;panelId:string;layout:PanelLayout|null;layoutState:string}
export type CurrentLayout=LayoutSnapshot&{layout:PanelLayout};
export interface GeometryChange {before:Geometry;after:Geometry}
export interface LayoutControl {
 current:()=>CurrentLayout|undefined;
 read:()=>Promise<LayoutSnapshot>;
 preview:(value:PanelLayout|undefined)=>void;
 accept:(value:LayoutSnapshot)=>void;
 replay:(change:GeometryChange)=>Promise<boolean>;
}
type Dimension='width'|'height';
interface Drag {pointer:number;element:HTMLElement;x:number;y:number;left:number;top:number;width:number;height:number;mode:'move'|ResizeDirection;start:PanelLayout;next:PanelLayout;siblings:Geometry[]}
export const fallbackLayout=(index:number):PanelLayout=>({x:index%2===0?.06:.52,y:.08+(Math.floor(index/2)%3)*.28,width:.42,height:.24,zIndex:index,locked:false,viewConfigJson:'{}'});
export function initialLayout(index:number,width=.42,height=.24):PanelLayout {const base=fallbackLayout(index);return {...base,width,height,x:Math.min(base.x,1-width),y:Math.min(base.y,1-height)};}
export function CanvasPanel({entry,label,context,index,hidden=false,editing,locale,ready,blocked,canDuplicate,selected,snap,onSelect,onInteracting,onMenu,onRemove,onDuplicate,registerGuard,registerLayout,onGeometryCommit,onLayoutWrite,children}:{entry:PanelEntry;label:string;context:string;index:number;hidden?:boolean;editing:boolean;locale:'zh'|'en';ready:boolean;blocked:boolean;canDuplicate:boolean;selected:boolean;snap:boolean;onSelect:()=>void;onInteracting:(active:boolean)=>void;onMenu:(menu:MenuState)=>void;onRemove:()=>Promise<void>;onDuplicate:(layout:PanelLayout)=>Promise<void>;registerGuard:(id:string,handler:()=>Promise<boolean>)=>()=>void;registerLayout:(id:string,control:LayoutControl)=>()=>void;onGeometryCommit:(entry:PanelEntry,change:GeometryChange)=>void;onLayoutWrite:(delta:1|-1)=>void;children:(layout:PanelLayout,blocked:boolean)=>ReactNode}){
 const [snapshot,setSnapshot]=useState<LayoutSnapshot>(),[draft,setDraft]=useState<PanelLayout>(),[error,setError]=useState(false),[busy,setBusy]=useState(false),[checked,setChecked]=useState(false),[guides,setGuides]=useState<Pick<LayoutUpdate,'verticalGuide'|'horizontalGuide'>>({});
 const [areaSize,setAreaSize]=useState({width:0,height:0}),[active,setActive]=useState<ResizeDirection|null>(null),[feedback,setFeedback]=useState<ResizeDirection|null>(null);
 const [dimension,setDimension]=useState<Dimension|null>(null),[dimensionText,setDimensionText]=useState(''),[dimensionError,setDimensionError]=useState('');
 // shortcut: M6 must persist this protected layout input across renderer/Root loss.
 const box=useRef<HTMLDivElement>(null),pending=useRef<unknown>(undefined),drag=useRef<Drag|undefined>(undefined),saving=useRef<Promise<boolean>|null>(null),snapshotRef=useRef(snapshot),blockedRef=useRef(blocked);
 const sizeEdit=useRef<{key:Dimension;text:string;initial:string;composing:boolean}|null>(null),inputs=useRef(new Map<Dimension,HTMLInputElement>()),hideTimer=useRef<ReturnType<typeof setTimeout>>(undefined),protect=useRef<()=>Promise<boolean>>(async()=>true),sizeErrorId=useId();
 snapshotRef.current=snapshot;blockedRef.current=blocked;
 const zh=locale==='zh',layout=draft??snapshot?.layout??fallbackLayout(index),disabled=blocked||busy||error||!!pending.current||!snapshot;
 const peers=()=>Array.from(box.current?.parentElement?.children??[]).filter((node):node is HTMLElement=>node instanceof HTMLElement&&!node.hidden&&node.dataset.rfPart==='canvas-panel');
 const topZ=()=>Math.max(0,...peers().map(node=>Number(node.dataset.z)||0)),bottomZ=()=>Math.min(0,...peers().map(node=>Number(node.dataset.z)||0));
 const front=()=>{const z=topZ();if(z<Number.MAX_SAFE_INTEGER)void save({...layout,zIndex:z+1});};
 const back=()=>{const z=bottomZ();if(z>-Number.MAX_SAFE_INTEGER)void save({...layout,zIndex:z-1});};
 const lock=()=>void save({...layout,locked:!layout.locked});
 useLayoutEffect(()=>{const ordered=peers().sort((a,b)=>Number(a.dataset.z)-Number(b.dataset.z));ordered.forEach((node,index)=>node.style.zIndex=String(index+1));},[hidden,layout.zIndex]);
 const read=()=>nativeInvoke<LayoutSnapshot>('platform.workspaces.layout.read',{workspaceId:entry.workspaceId,panelId:entry.panelId});
 useEffect(()=>{if(!ready)return;let mounted=true;void read().then(value=>{if(mounted){snapshotRef.current=value;setSnapshot(value);}}).catch(()=>{if(mounted)setError(true);});return()=>{mounted=false;};},[entry.workspaceId,entry.panelId,ready]);
 const save=(change:PanelLayout|GeometryChange):Promise<boolean>=>{
  const current=snapshotRef.current;if(!current||pending.current||saving.current||blockedRef.current||drag.current||sizeEdit.current)return Promise.resolve(false);
  const replay='before' in change;
  if(!replay&&current.layout&&JSON.stringify(current.layout)===JSON.stringify(change))return Promise.resolve(true);
  setBusy(true);onLayoutWrite(1);
  const task=(async()=>{
   try{
    let base=current,next:PanelLayout;
    if(replay){
     base=await read();snapshotRef.current=base;setSnapshot(base);
     if(!base.layout||base.layout.locked||!sameGeometry(base.layout,change.before))return false;
     next={...base.layout,...change.after};
    }else next=change;
    setDraft(next);
    const input={context,workspaceId:entry.workspaceId,panelId:entry.panelId,layoutState:base.layoutState,layout:next};pending.current=input;
    const value=await nativeInvoke<LayoutSnapshot>('platform.workspaces.layout.write',input);
    snapshotRef.current=value;setSnapshot(value);setDraft(undefined);pending.current=undefined;setError(false);
    if(!replay&&editing&&value.layout){
     const before=geometry(base.layout??fallbackLayout(index)),after=geometry(value.layout);
     if(!sameGeometry(before,after))onGeometryCommit(entry,{before,after});
    }
    return true;
   }catch{
    if(pending.current){setChecked(false);setError(true);}
    return false;
   }
  })();
  saving.current=task;
  void task.finally(()=>{saving.current=null;setBusy(false);onLayoutWrite(-1);});
  return task;
 };
 const current=()=>{
  const value=snapshotRef.current;
  if(!value||error||pending.current||saving.current||drag.current||sizeEdit.current)return undefined;
  return {...value,layout:value.layout??fallbackLayout(index)};
 };
 const accept=(value:LayoutSnapshot)=>{snapshotRef.current=value;setSnapshot(value);setDraft(undefined);};
 const control=useRef<LayoutControl>({current,read,preview:setDraft,accept,replay:save});
 control.current={current,read,preview:setDraft,accept,replay:save};
 useEffect(()=>registerLayout(entry.panelId,{
  current:()=>control.current.current(),read:()=>control.current.read(),preview:value=>control.current.preview(value),
  accept:value=>control.current.accept(value),replay:change=>control.current.replay(change),
 }),[entry.panelId,registerLayout]);
 const check=async()=>{if(busy)return;setBusy(true);try{const value=await read();snapshotRef.current=value;setSnapshot(value);if(pending.current)setChecked(true);else setError(false);}catch{setError(true);}finally{setBusy(false);}};
 const hideFeedback=()=>{clearTimeout(hideTimer.current);hideTimer.current=setTimeout(()=>{if(!sizeEdit.current)setFeedback(null);},1300);};
 const cancel=()=>{const current=drag.current;if(!current)return;drag.current=undefined;if(current.element.hasPointerCapture(current.pointer))current.element.releasePointerCapture(current.pointer);setDraft(undefined);setGuides({});setActive(null);setFeedback(null);onInteracting(false);};
 useEffect(()=>{if(!editing||!selected||blocked)cancel();if(!selected&&!sizeEdit.current){clearTimeout(hideTimer.current);setFeedback(null);}},[editing,selected,blocked]);
 useEffect(()=>{
  const parent=box.current?.parentElement,measure=()=>{const bounds=parent?.getBoundingClientRect();if(!bounds)return;setAreaSize(old=>old.width===bounds.width&&old.height===bounds.height?old:{width:bounds.width,height:bounds.height});const current=drag.current;if(current&&(current.width!==bounds.width||current.height!==bounds.height))cancel();};
  const observer=new ResizeObserver(measure);if(parent)observer.observe(parent);measure();
  const blur=()=>cancel(),escape=(event:KeyboardEvent)=>{if(event.key==='Escape'&&!event.isComposing&&drag.current){event.preventDefault();event.stopImmediatePropagation();cancel();}};
  window.addEventListener('blur',blur);window.addEventListener('keydown',escape,true);
  return()=>{observer.disconnect();window.removeEventListener('blur',blur);window.removeEventListener('keydown',escape,true);clearTimeout(hideTimer.current);cancel();};
 },[]);
 const siblings=():Geometry[]=>peers().filter(node=>node!==box.current).flatMap(node=>{try{const values=JSON.parse(node.dataset.layoutGeometry??'null');if(Array.isArray(values)&&values.length===4&&values.every(value=>typeof value==='number'&&Number.isFinite(value)))return [{x:values[0],y:values[1],width:values[2],height:values[3]}];}catch{}return [];});
 const begin=(event:ReactPointerEvent<HTMLElement>,mode:'move'|ResizeDirection)=>{
  if(event.button!==0||!event.isPrimary)return;onSelect();if(drag.current||layout.locked||disabled||sizeEdit.current||!box.current?.parentElement)return;
  const area=box.current.parentElement.getBoundingClientRect();if(!area.width||!area.height)return;
  event.preventDefault();event.currentTarget.focus({preventScroll:true});if(event.isTrusted)event.currentTarget.setPointerCapture(event.pointerId);onInteracting(true);setGuides({});clearTimeout(hideTimer.current);
  if(mode!=='move'){setActive(mode);setFeedback(mode);}else setFeedback(null);
  drag.current={pointer:event.pointerId,element:event.currentTarget,x:event.clientX,y:event.clientY,left:area.left,top:area.top,width:area.width,height:area.height,mode,start:layout,next:layout,siblings:siblings()};
 };
 const move=(event:ReactPointerEvent<HTMLElement>)=>{
  const current=drag.current;if(!current||event.pointerId!==current.pointer)return;
  const area=box.current?.parentElement?.getBoundingClientRect();if(!area||area.width!==current.width||area.height!==current.height){cancel();return;}
  const dx=(event.clientX-current.x-(area.left-current.left))/current.width,dy=(event.clientY-current.y-(area.top-current.top))/current.height;
  const next=current.mode==='move'?moveLayout(current.start,dx,dy,current.siblings,snap):resizeLayout(current.start,current.mode,dx,dy,current.siblings,snap,event.shiftKey);
  current.next=next.layout;setDraft(next.layout);setGuides(next);
 };
 const cancelPointer=(event:ReactPointerEvent<HTMLElement>)=>{if(drag.current?.pointer===event.pointerId)cancel();};
 const end=(event:ReactPointerEvent<HTMLElement>)=>{const current=drag.current;if(!current||current.pointer!==event.pointerId)return;drag.current=undefined;if(current.element.hasPointerCapture(current.pointer))current.element.releasePointerCapture(current.pointer);setActive(null);setGuides({});onInteracting(false);if(current.mode!=='move')hideFeedback();if(JSON.stringify(current.next)!==JSON.stringify(current.start))void save(current.next);else setDraft(undefined);};
 const cancelDimension=()=>{sizeEdit.current=null;setDimension(null);setDimensionError('');onInteracting(false);hideFeedback();};
 const commitDimension=async()=>{
  const field=sizeEdit.current;if(!field)return true;if(field.composing||drag.current)return false;if(field.text===field.initial){cancelDimension();return true;}
  const bounds=box.current?.parentElement?.getBoundingClientRect();if(!bounds)return false;const length=bounds[field.key],position=field.key==='width'?layout.x:layout.y,min=Math.ceil(length*minimum),max=Math.floor(length*(1-position)),value=Number(field.text);
  if(!/^\d+$/.test(field.text)||!Number.isSafeInteger(value)||value<min||value>max){setDimensionError(translate(zh, "workbench.enterAnIntegerFromTo", [min, max]));return false;}
  sizeEdit.current=null;setDimension(null);setDimensionError('');onInteracting(false);hideFeedback();return save({...layout,[field.key]:value/length});
 };
 const beginDimension=(key:Dimension)=>{if(disabled||layout.locked||sizeEdit.current)return;clearTimeout(hideTimer.current);const value=String(Math.round(layout[key]*areaSize[key]));sizeEdit.current={key,text:value,initial:value,composing:false};setDimensionText(value);setDimension(key);setDimensionError('');setFeedback('bottomRight');onInteracting(true);};
 useLayoutEffect(()=>{if(dimension){inputs.current.get(dimension)?.focus({preventScroll:true});inputs.current.get(dimension)?.select();}},[dimension]);
 protect.current=async()=>{if(drag.current)return false;if(sizeEdit.current&&!await commitDimension())return false;if(saving.current&&!await saving.current)return false;return !pending.current;};
 useEffect(()=>registerGuard(entry.panelId,()=>protect.current()),[entry.panelId,registerGuard]);
 const key=(event:ReactKeyboardEvent<HTMLElement>,mode:'move'|ResizeDirection)=>{
  if(event.nativeEvent.isComposing)return;
  if(event.key==='Escape'&&drag.current){event.preventDefault();cancel();return;}
  if(drag.current)return;
  if(event.key==='Enter'&&mode!=='move'){event.preventDefault();beginDimension(mode==='top'||mode==='bottom'?'height':'width');return;}
  if(!['ArrowLeft','ArrowRight','ArrowUp','ArrowDown'].includes(event.key)||disabled||layout.locked||sizeEdit.current)return;
  const area=box.current?.parentElement?.getBoundingClientRect();if(!area?.width||!area.height)return;
  event.preventDefault();const step=event.shiftKey?10:1,dx=event.key==='ArrowLeft'?-step/area.width:event.key==='ArrowRight'?step/area.width:0,dy=event.key==='ArrowUp'?-step/area.height:event.key==='ArrowDown'?step/area.height:0;
  const next=mode==='move'?moveLayout(layout,dx,dy,[],false):resizeLayout(layout,mode,dx,dy,[],false);if(mode!=='move'){setFeedback(mode);hideFeedback();}void save(next.layout);
 };
 const actions:MenuState['actions']=[{label:translate(zh, "workbench.fillWorkspace"),disabled:disabled||layout.locked,run:()=>{void save({...layout,x:0,y:0,width:1,height:1});}},{label:translate(zh, "workbench.bringPanelToFront"),disabled:disabled||topZ()>=Number.MAX_SAFE_INTEGER,run:front},{label:translate(zh, "workbench.sendPanelToBack"),disabled:disabled||bottomZ()<=-Number.MAX_SAFE_INTEGER,run:back},{label:translate(zh, "workbench.duplicatePanel"),disabled:disabled||!canDuplicate||topZ()>=Number.MAX_SAFE_INTEGER,run:()=>{void onDuplicate(layout).catch(()=>{});}},{label:layout.locked?(translate(zh, "workbench.unlockPanel")):(translate(zh, "workbench.lockPanel")),disabled,run:lock},{label:translate(zh, "workbench.removePanel"),disabled,run:()=>{void onRemove().catch(()=>{});}}];
 const errorContent=error&&<div role="alert" data-rf-part="layout-error">{translate(zh, "workbench.layoutUnconfirmedInputKept")}<button type="button" disabled={busy} onClick={()=>void check()}>{translate(zh, "workbench.checkLayout")}</button>{checked&&<button type="button" disabled={busy} onClick={()=>{setDraft(undefined);pending.current=undefined;setChecked(false);setError(false);}}>{translate(zh, "workbench.useSavedLayout")}</button>}</div>;
 const right=feedback==='right'||feedback==='topRight'||feedback==='bottomRight',left=feedback==='left'||feedback==='topLeft'||feedback==='bottomLeft',top=feedback==='top'||feedback==='topLeft'||feedback==='topRight',bottom=feedback==='bottom'||feedback==='bottomLeft'||feedback==='bottomRight';
 const corner=(left||right)&&(top||bottom),showWidth=!!feedback&&(left||right),showHeight=!!feedback&&(top||bottom);
 const fullBleed=layout.x===0&&layout.y===0&&layout.width===1&&layout.height===1;
 return <div ref={box} hidden={hidden} tabIndex={0} data-rf-part="canvas-panel" data-selected={editing&&selected} data-dragging={!!drag.current||undefined} data-locked={layout.locked||undefined} data-full-bleed={fullBleed} data-panel-id={entry.panelId} data-z={layout.zIndex} data-layout-geometry={JSON.stringify([layout.x,layout.y,layout.width,layout.height])} data-layout-state={snapshot?.layoutState}
  style={{left:layout.x*100+'%',top:layout.y*100+'%',width:layout.width*100+'%',height:layout.height*100+'%',zIndex:1}}
  onContextMenu={event=>{if(event.defaultPrevented)return;event.preventDefault();event.stopPropagation();if(drag.current){cancel();return;}onSelect();onMenu({x:event.clientX,y:event.clientY,label:translate(zh, "workbench.panelActions"),returnFocus:box.current,actions:editing?actions:[]});}}>
  {snapshot&&children(layout,error||busy||blocked)}
  {!snapshot&&!error&&<p role="status">{translate(zh, "workbench.readingLayout")}</p>}
  {editing&&snapshot&&<div data-rf-part="layout-mask" role="button" tabIndex={0} aria-label={(layout.locked?(translate(zh, "workbench.selectPanel")):(translate(zh, "workbench.movePanel")))+label} aria-pressed={selected} aria-disabled={disabled} onPointerDown={event=>begin(event,'move')} onPointerMove={move} onPointerUp={end} onPointerCancel={cancelPointer} onLostPointerCapture={cancelPointer} onKeyDown={event=>{if(event.key===' '||event.key==='Enter'){event.preventDefault();onSelect();}else key(event,'move');}} onFocus={onSelect}/>}
  {editing&&box.current?.parentElement&&createPortal(<div data-rf-part="layout-selection" data-full-bleed={fullBleed} data-selection-for={entry.panelId} style={{left:layout.x*100+'%',top:layout.y*100+'%',width:layout.width*100+'%',height:layout.height*100+'%'}}>
  {selected&&snapshot&&!error&&<div data-rf-part="layout-selection-outline">
   <svg data-rf-part="layout-bounds" aria-hidden="true"><rect/></svg>
   <div data-rf-part="layout-controls" role="toolbar" aria-label={(translate(zh, "workbench.panelControls"))+label}>
    <button type="button" aria-label={translate(zh, "workbench.panelStackingOrder")} title={translate(zh, "workbench.panelStackingOrder")} disabled={disabled} onClick={event=>onMenu({x:0,y:0,anchor:event.currentTarget,returnFocus:event.currentTarget,label:translate(zh, "workbench.stackingOrder"),actions:actions.slice(1,3)})}><Icon name="reeflat-layers"/></button>
    <button type="button" disabled={disabled} aria-label={layout.locked?(translate(zh, "workbench.unlockPanel")):(translate(zh, "workbench.lockPanel"))} title={layout.locked?(translate(zh, "workbench.unlockPanel")):(translate(zh, "workbench.lockPanel"))} aria-pressed={layout.locked} onClick={lock}><Icon name={layout.locked?'reeflat-lock':'reeflat-unlock'}/></button>
    <button type="button" disabled={disabled} aria-label={translate(zh, "workbench.removePanel")} title={translate(zh, "workbench.removePanel")} onClick={()=>{void onRemove().catch(()=>{});}}><Icon name="reeflat-delete"/></button>
   </div>
   <ResizeHandles space={{left:layout.x*areaSize.width,right:(1-layout.x-layout.width)*areaSize.width,top:layout.y*areaSize.height,bottom:(1-layout.y-layout.height)*areaSize.height}} active={active} disabled={disabled||layout.locked} locale={locale} label={label} onBegin={begin} onMove={move} onEnd={end} onCancel={cancelPointer} onKey={key}/>
  </div>}
  {snapshot&&(selected||dimension)&&<div data-rf-part="layout-size-feedback" data-visible={!!feedback||!!dimension} aria-hidden={!feedback&&!dimension} inert={!feedback&&!dimension}>
   {(feedback==='left'||feedback==='right')&&<i data-axis="horizontal"/>}{(feedback==='top'||feedback==='bottom')&&<i data-axis="vertical"/>}
   {(['width','height'] as const).map(field=>{const shown=dimension!==null||field==='width'&&showWidth||field==='height'&&showHeight,x=field==='width'?(right?'calc(100% - 32px)':'32px'):(corner?(left?'0%':'100%'):'50%'),y=field==='height'?(bottom?'calc(100% - 25px)':'25px'):(corner?(top?'0%':'100%'):'50%');return <label key={field} data-dimension={field} data-visible={shown} data-editing={dimension===field} aria-hidden={!shown} inert={!shown} style={{left:`clamp(${(dimension?48:28)-layout.x*areaSize.width}px, ${dimension?(field==='width'?'calc(100% - 32px)':'100%'):x}, ${areaSize.width*(1-layout.x)-28}px)`,top:`clamp(${14-layout.y*areaSize.height}px, ${dimension?(field==='width'?'100%':'calc(100% - 25px)'):y}, ${areaSize.height*(1-layout.y)-14}px)`}}>
    {dimension===field&&<button type="button" data-size-apply aria-label={translate(zh, field==='width' ? "workbench.applyPanelWidth" : "workbench.applyPanelHeight")} onPointerDown={event=>event.preventDefault()} onClick={()=>{void commitDimension();}}>=</button>}
    <input ref={node=>{if(node)inputs.current.set(field,node);else inputs.current.delete(field);}} type="text" inputMode="numeric" aria-label={translate(zh, field==='width' ? "workbench.panelWidth" : "workbench.panelHeight")} readOnly={dimension!==field} disabled={disabled||layout.locked} aria-invalid={dimension===field&&!!dimensionError} aria-describedby={dimension===field&&dimensionError?sizeErrorId:undefined} value={dimension===field?dimensionText:String(Math.round(layout[field]*areaSize[field]))} style={{width:Math.min(5,Math.max(1,(dimension===field?dimensionText:String(Math.round(layout[field]*areaSize[field]))).length))+'ch'}}
     onClick={()=>beginDimension(field)} onChange={event=>{if(sizeEdit.current?.key===field){sizeEdit.current.text=event.currentTarget.value;setDimensionText(event.currentTarget.value);setDimensionError('');}}}
     onCompositionStart={()=>{if(sizeEdit.current)sizeEdit.current.composing=true;}} onCompositionEnd={event=>{if(sizeEdit.current){sizeEdit.current.composing=false;sizeEdit.current.text=event.currentTarget.value;if(document.activeElement!==event.currentTarget)void commitDimension();}}}
     onBlur={event=>{if(sizeEdit.current?.key===field&&!(event.relatedTarget instanceof Element&&event.relatedTarget.hasAttribute('data-size-apply')))void commitDimension();}}
     onKeyDown={event=>{event.stopPropagation();if(event.nativeEvent.isComposing||sizeEdit.current?.composing)return;if(event.key==='Escape'){event.preventDefault();cancelDimension();box.current?.focus({preventScroll:true});}else if(event.key==='Enter'&&dimension===field){event.preventDefault();void commitDimension();}}}/>
   </label>;})}
   {dimensionError&&<span id={sizeErrorId} role="alert">{dimensionError}</span>}
  </div>}
  {errorContent}
  </div>,box.current.parentElement)}
  {box.current?.parentElement&&(guides.verticalGuide!==undefined||guides.horizontalGuide!==undefined)&&createPortal(
   <div data-rf-part="layout-guides" aria-hidden="true">
    {guides.verticalGuide!==undefined&&<i data-axis="vertical" style={{left:`min(${guides.verticalGuide*100}%, calc(100% - 1px))`}}/>}
    {guides.horizontalGuide!==undefined&&<i data-axis="horizontal" style={{top:`min(${guides.horizontalGuide*100}%, calc(100% - 1px))`}}/>}
   </div>,box.current.parentElement)}

  {!editing&&errorContent}
 </div>;
}
