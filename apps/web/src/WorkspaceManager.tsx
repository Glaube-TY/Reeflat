import {translate} from '../../../packages/i18n/messages.mts';
import {useRef,useState,type DragEvent,type ReactNode} from 'react';
import {useLayer} from './overlays';
import {createPortal} from 'react-dom';
const transfer='application/x-reeflat-workspace';
interface Workspace {id:string;name:string}
export interface WorkspaceOrderScope {state:string;context:string}
export function WorkspaceList({workspaces,scope,disabled,reorderBlocked,locale,currentId,edit,onSelect,onReorder}:{workspaces:Workspace[];scope:WorkspaceOrderScope;disabled:boolean;reorderBlocked:boolean;locale:'zh'|'en';currentId:string;edit?:{id:string;content:ReactNode};onSelect:(id:string)=>void;onReorder:(order:string[],scope:WorkspaceOrderScope)=>Promise<void>}){
 const root=useRef<HTMLElement>(null),[dropAt,setDropAt]=useState<{id:string;after:boolean}>(),zh=locale==='zh';
 const entries=edit&&!workspaces.some(row=>row.id===edit.id)?[...workspaces,{id:edit.id,name:''}]:workspaces;
 const move=(id:string,direction:number)=>{const order=workspaces.map(row=>row.id),index=order.indexOf(id),next=index+direction;if(disabled||reorderBlocked||edit||index<0||next<0||next>=order.length)return;[order[index],order[next]]=[order[next],order[index]];void onReorder(order,scope).catch(()=>{}).finally(()=>requestAnimationFrame(()=>root.current?.querySelector<HTMLButtonElement>('[data-workspace-id="'+id+'"]')?.focus()));};
 const drop=(event:DragEvent<HTMLButtonElement>,target:string)=>{
  setDropAt(undefined);if(disabled||reorderBlocked||edit||!event.dataTransfer.types.includes(transfer))return;event.preventDefault();
  const text=event.dataTransfer.getData(transfer);if(text.length>1024)return;
  try{const source=JSON.parse(text);if(typeof source.id!=='string'||typeof source.state!=='string'||typeof source.context!=='string'||!workspaces.some(row=>row.id===source.id)||source.id===target)return;
   const order=workspaces.map(row=>row.id).filter(id=>id!==source.id),rect=event.currentTarget.getBoundingClientRect(),index=order.indexOf(target)+(event.clientY>rect.y+rect.height/2?1:0);order.splice(index,0,source.id);void onReorder(order,{state:source.state,context:source.context}).catch(()=>{});
  }catch{}
 };
 return <section ref={root} data-rf-part="workspace-list" tabIndex={0} aria-label={translate(zh, "workbench.workspaces")}>
  {entries.map(row=>row.id===edit?.id?<div key={row.id} data-workspace-id={row.id} data-rf-part="workspace-name-row">{edit.content}</div>:<button type="button" key={row.id} data-workspace-id={row.id} data-drop={dropAt?.id===row.id?(dropAt.after?'after':'before'):undefined} aria-current={row.id===currentId?'true':undefined} aria-description={translate(zh, "workbench.dragToReorderOrPressAltWithThe")} disabled={disabled} draggable={!disabled&&!reorderBlocked&&!edit} onClick={()=>onSelect(row.id)} onDragStart={event=>{event.dataTransfer.effectAllowed='move';event.dataTransfer.setData(transfer,JSON.stringify({id:row.id,...scope}));}} onDragOver={event=>{if(!disabled&&!reorderBlocked&&!edit&&event.dataTransfer.types.includes(transfer)){event.preventDefault();event.dataTransfer.dropEffect='move';const after=event.clientY>event.currentTarget.getBoundingClientRect().y+event.currentTarget.offsetHeight/2;setDropAt(current=>current?.id===row.id&&current.after===after?current:{id:row.id,after});}}} onDragLeave={()=>setDropAt(undefined)} onDragEnd={()=>setDropAt(undefined)} onDrop={event=>drop(event,row.id)} onKeyDown={event=>{if(event.altKey&&(event.key==='ArrowUp'||event.key==='ArrowDown')){event.preventDefault();move(row.id,event.key==='ArrowUp'?-1:1);}}}><span>{row.name}</span></button>)}
 </section>;
}
export function WorkspaceManager({title,busy,blocked,locale,returnFocus,children,onClose}:{title:string;busy:boolean;blocked:boolean;locale:'zh'|'en';returnFocus:HTMLElement|null;children:ReactNode;onClose:()=>void}){
 const root=useRef<HTMLDialogElement>(null),zh=locale==='zh';
 useLayer(root,true,{modal:true,returnFocus,onDismiss:()=>{if(!busy)onClose();},initialFocus:'#workspace-manager-title'});
 return createPortal(<dialog ref={root} data-rf-part="workspace-manager" aria-labelledby="workspace-manager-title" aria-busy={busy}>
  <header><h2 id="workspace-manager-title" tabIndex={-1}>{title}</h2>{blocked&&<button type="button" disabled={busy} onClick={onClose}>{translate(zh, "workbench.closeAndKeepInput")}</button>}</header>
  <div data-rf-part="workspace-manager-body">{children}</div>
 </dialog>,document.body);
}
