import {translate} from '../../i18n/messages.mts';
import {createContext,useContext,useEffect,useLayoutEffect,useRef,useState,type ReactNode} from 'react';
import {OperationError,type Invoke} from '@reeflat/contracts';
import {DocumentIcon} from '../../../sdk/plugin/emoji-react.js';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import type {DocumentIconValue} from '../../../sdk/plugin/document-icon.js';
import {useHoverPreview,type PreviewProtection} from '../../../sdk/plugin/hover-react';
import {notify} from '../../../sdk/plugin/ui.js';
import {useContextMenu,type MenuAction} from '../../../sdk/plugin/menu-react';

export interface SummaryViewProps {
 invoke:Invoke;
 interact?:Invoke;
 openPrimary?:()=>Promise<unknown>;
 size?:'W'|'S';
 options?:Readonly<Record<string,string>>;
 locale:'zh'|'en';
 visible:boolean;
 available:boolean;
 readOnly:boolean;
 version:string;
 openDetail:(viewKey:string,operation:string,input:{id:string},focus?:boolean)=>Promise<unknown>;
}
export interface SummaryItem {id:string;title:string;detail?:string;icon?:DocumentIconValue;due?:'today'|'overdue'}
export interface SummaryPage {items:SummaryItem[];next?:(signal:AbortSignal)=>Promise<SummaryPage>}
export const MobileSummaryIcon=createContext<ReactNode>(<Icon name="reeflat-component" size={16}/>);
export type SummaryRead=(signal:AbortSignal)=>Promise<'updated'|'failed'|'deferred'>;
export const MobileSummaryRefresh=createContext<((read:SummaryRead)=>()=>void)|null>(null);

export function SummaryList({title,locale,available,visible,readOnly,version,load,onOpen,openPrimary,empty,limit,menu,renderPreview,controls,queryScope,labels}:{
 title:string;locale:'zh'|'en';available:boolean;visible:boolean;readOnly:boolean;version:string;
 load:(signal:AbortSignal)=>Promise<SummaryItem[]|SummaryPage>;onOpen:(id:string)=>Promise<unknown>;openPrimary?:SummaryViewProps['openPrimary'];empty:string;
 limit?:number;menu?:(dismissPreview:()=>Promise<boolean>)=>MenuAction[];
 controls?:ReactNode;queryScope?:string;
 labels?:{more:string;loadMoreFailed:string;previewOpenFailed:string};
 renderPreview?:(item:SummaryItem,protect:PreviewProtection,open:(id:string)=>Promise<void>)=>ReactNode;
}){
 const titleIcon=useContext(MobileSummaryIcon);
 const zh=locale==='zh', [items,setItems]=useState<SummaryItem[]>([]),[loaded,setLoaded]=useState(''),[attempt,setAttempt]=useState(0);
 const [readError,setReadError]=useState(false),[openError,setOpenError]=useState(''),[opening,setOpening]=useState(false);
 const contextMenu=useContextMenu(),menuScope=useRef<HTMLElement|null>(null),action=useRef(false),key=locale+'/'+version+'/'+attempt;
 const [next,setNext]=useState<SummaryPage['next']>(),[paging,setPaging]=useState(false),pageRequest=useRef<AbortController|undefined>(undefined);
 const register=useContext(MobileSummaryRefresh);
 const scopeKey=JSON.stringify([queryScope,available,readOnly,register?version.split('/')[0]:'']);
 const [shownScope,setShownScope]=useState(scopeKey);
 const rows=shownScope!==scopeKey?[]:limit===undefined?items:items.slice(0,limit);
 const firstPage=useRef<{controller:AbortController;result:ReturnType<SummaryRead>}|null>(null);
 const deferred=useRef(false),anchor=useRef<{id?:string;offset:number;top:number}|null>(null);
 const content=useRef<HTMLDivElement>(null);
 useLayoutEffect(()=>{
  setPaging(false);
  if(shownScope!==scopeKey){
   setItems([]);setNext(undefined);setLoaded('');setShownScope(scopeKey);setReadError(false);
   if(content.current)content.current.scrollTop=0;
  }
  return ()=>{
   firstPage.current?.controller.abort();firstPage.current=null;
   pageRequest.current?.abort();pageRequest.current=undefined;
   anchor.current=null;
  };
 },[available,visible,key,scopeKey]);
 useLayoutEffect(()=>{
  const list=content.current,saved=anchor.current;
  if(!list||!saved)return;
  anchor.current=null;
  const row=saved.id&&list.querySelector<HTMLElement>('[data-rf-summary-item="'+CSS.escape(saved.id)+'"]');
  list.scrollTop=row?list.scrollTop+row.getBoundingClientRect().top-list.getBoundingClientRect().top-saved.offset:saved.top;
 },[items]);
 const hover=useHoverPreview<SummaryItem>({
  visible:visible&&available,
  selector:'button[data-rf-summary-item]',
  identify:anchor=>rows.find(item=>item.id===anchor.dataset.rfSummaryItem),
  render:renderPreview&&!openPrimary?(item,protect)=>renderPreview(item,protect,open):undefined,
  contextMenuScope:menuScope,
 });
 useLayoutEffect(()=>{
  const scope=hover.scope.current;
  if(!scope||!visible||!available||!menu)return;
  const panel=scope.closest<HTMLElement>('[data-rf-part=panel]');
  const shell=panel?.closest<HTMLElement>('[data-rf-part=canvas-panel]')??panel??scope;
  menuScope.current=shell;
  const openMenu=(event:MouseEvent)=>{
   const target=event.target instanceof Element?event.target:null;
   const layer=target?.closest('[data-rf-layer]');
   if(event.defaultPrevented||panel?.inert||layer&&shell.contains(layer))return;
   event.preventDefault();event.stopPropagation();
   const returnFocus=target?.closest<HTMLButtonElement>('button')??scope,bounds=returnFocus.getBoundingClientRect();
   contextMenu({label:title,x:event.clientX||bounds.left,y:event.clientY||bounds.bottom,returnFocus,actions:menu(hover.dismiss)});
  };
  shell.addEventListener('contextmenu',openMenu);
  return()=>{shell.removeEventListener('contextmenu',openMenu);menuScope.current=null;};
 },[hover.scope,hover.dismiss,contextMenu,menu,visible,available,title]);
 const readFirst:SummaryRead=async owner=>{
  if(owner.aborted||!available)return 'deferred';
  if(!visible||hover.active){deferred.current=true;return 'deferred';}
  if(firstPage.current)return firstPage.current.result;
  pageRequest.current?.abort();pageRequest.current=undefined;setPaging(false);
  const controller=new AbortController(),signal=controller.signal;
  const cancel=()=>controller.abort();
  owner.addEventListener('abort',cancel,{once:true});
  setReadError(false);
  const result:ReturnType<SummaryRead>=Promise.resolve().then(()=>load(signal)).then(first=>{
   if(signal.aborted)return 'deferred' as const;
   const page=Array.isArray(first)?{items:first,next:undefined}:first;
   const list=content.current;
   if(register&&list&&list.scrollTop>0){
    const top=list.getBoundingClientRect().top;
    const row=Array.from(list.querySelectorAll<HTMLElement>('[data-rf-summary-item]')).find(item=>item.getBoundingClientRect().bottom>top);
    anchor.current={id:row?.dataset.rfSummaryItem,offset:row?row.getBoundingClientRect().top-top:0,top:list.scrollTop};
   }
   setItems(page.items);setShownScope(scopeKey);setNext(()=>page.next);setLoaded(key);
   return 'updated' as const;
  },()=>{
   if(signal.aborted)return 'deferred' as const;
   setReadError(true);return 'failed' as const;
  }).finally(()=>{
   owner.removeEventListener('abort',cancel);
   if(firstPage.current?.controller===controller)firstPage.current=null;
  });
  firstPage.current={controller,result};
  return result;
 };
 useLayoutEffect(()=>register?.(readFirst),[register,available,visible,hover.active,scopeKey,key,load]);
 useEffect(()=>{
  if(!available||!visible||hover.active||loaded===key&&!deferred.current)return;
  deferred.current=false;
  void readFirst(new AbortController().signal);
 },[available,visible,hover.active,loaded,key,load,scopeKey]);
 async function loadNext(){
  if(!available||!visible||!next||firstPage.current||pageRequest.current||loaded!==key||scopeKey!==shownScope)return;
  const request=new AbortController(),signal=request.signal;
  pageRequest.current=request;setPaging(true);
  try{
   const page=await next(signal);
   if(!signal.aborted){setItems(items=>[...items,...page.items]);setNext(()=>page.next);}
  }catch(error){
   if(signal.aborted)return;
   if(error instanceof OperationError&&error.code==='conflict')setAttempt(value=>value+1);
   else notify(labels?.loadMoreFailed??translate(zh, "sdk.unableToLoad"),{key:'summary-next-page',tone:'error',duration:4500});
  }finally{if(pageRequest.current===request){pageRequest.current=undefined;setPaging(false);}}
 }
 async function open(id?:string){
  if(!available||!visible||action.current||id!==undefined&&readOnly)return;
  action.current=true;setOpening(true);setOpenError('');
  try{
   if(!await hover.dismiss())return;
   if(id===undefined)await openPrimary?.();
   else await onOpen(id);
  }
  catch(error){
   if(error instanceof Error&&error.message==='main_view_required'){
    notify(translate(zh, "sdk.addTheMainPanelForThisPluginFirst"),{key:'summary-main-required',tone:'info'});
   }else if(renderPreview){
    notify(labels?.previewOpenFailed??translate(zh, "sdk.unableToOpenDetails"),{key:'summary-open-note',tone:'error',duration:4500});
   }else setOpenError(translate(zh, "sdk.unableToOpenDetails"));
  }finally{action.current=false;setOpening(false);}
 }
 return <>{available&&<section ref={hover.scope} {...hover.triggers} data-rf-ui="summary" aria-label={title} aria-busy={loaded!==key&&!readError||opening} tabIndex={menu?-1:undefined}>
  {openPrimary?<header data-rf-part="summary-header">
   <h2><button type="button" data-rf-variant="ghost" disabled={opening} onClick={()=>void open()}>
    {titleIcon}<span>{title}</span><Icon name="reeflat-chevron-right" size={16}/>
   </button></h2>
   {menu&&<button type="button" data-rf-variant="ghost" aria-label={translate(zh,'workbench.componentMenu')} aria-haspopup="menu" disabled={opening||!visible}
    onClick={event=>{
     const anchor=event.currentTarget,bounds=anchor.getBoundingClientRect();
     contextMenu({label:title,x:bounds.left,y:bounds.bottom,anchor,returnFocus:anchor,actions:menu(hover.dismiss)});
    }}><Icon name="reeflat-more" size={18}/></button>}
  </header>:<h2>{title}</h2>}
  <div ref={content} data-rf-part="summary-content">
  {controls}
  {!!rows.length&&<ul>{rows.map(item=><li key={item.id}><button type="button" data-rf-variant="ghost" disabled={opening} aria-disabled={readOnly||undefined} tabIndex={readOnly?-1:undefined} title={item.title} onClick={()=>void open(item.id)}
   data-rf-summary-item={item.id} aria-haspopup={renderPreview&&!openPrimary?'dialog':undefined}
   aria-keyshortcuts={renderPreview&&!openPrimary?'Alt+ArrowDown':undefined} aria-controls={hover.active===item.id?hover.id:undefined}>
   {item.icon!==undefined&&<DocumentIcon value={item.icon}/>}
   <span data-rf-part="summary-item-title">{item.title}</span>{item.detail&&<small data-rf-due={item.due}>{item.detail}</small>}
  </button></li>)}</ul>}
  {readError?<p role="status">{translate(zh, "sdk.unableToLoad")} <button type="button" data-rf-variant="text" onClick={()=>setAttempt(value=>value+1)}>{translate(zh, "sdk.retry")}</button></p>
   :!rows.length&&!next&&(loaded!==key?<p role="status">{translate(zh, "sdk.loading")}</p>:<p>{empty}</p>)}
  {next&&loaded===key&&<button type="button" data-rf-variant="text" disabled={paging} aria-busy={paging}
   onClick={()=>void loadNext()}>{labels?.more??translate(zh, "sdk.loadMore")}</button>}
  {openError&&<p role="status">{openError}</p>}
  </div>
 </section>}{hover.layer}</>;
}
