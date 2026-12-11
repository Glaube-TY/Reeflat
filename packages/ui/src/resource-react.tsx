import {translate} from '../../i18n/messages.mts';
import {useEffect,useMemo,useRef,useState,type CSSProperties,type KeyboardEvent,type MouseEvent,type ReactNode} from 'react';
import type {Invoke} from '@reeflat/contracts';
import {Icon} from '../../../sdk/plugin/icons-react.js';
import type {MenuAction} from '../../../sdk/plugin/menu-react';
import {defaultResourceDisplay,type ResourceDisplay} from '../../../sdk/plugin/resource-display.js';
export {defaultResourceDisplay,resourceDisplay} from '../../../sdk/plugin/resource-display.js';
export type {ResourceDisplay} from '../../../sdk/plugin/resource-display.js';
export function resourceDisplayActions(display:ResourceDisplay,zh:boolean,disabled:boolean,change:(patch:Partial<ResourceDisplay>)=>void):MenuAction[]{
 return [
  {key:'resource-view',label:translate(zh, "sdk.view"),icon:'reeflat-grid-3x3',children:[
   ...(['small','medium','large'] as const).map((iconSize,i)=>({key:iconSize,label:translate(zh, (["sdk.resource.smallIcons", "sdk.resource.mediumIcons", "sdk.resource.largeIcons"] as const)[i]),checked:display.iconSize===iconSize,disabled,run:()=>change({iconSize})})),
   ...(['row','column'] as const).map((flow,i)=>({key:flow,group:'flow',label:translate(zh, (["sdk.resource.acrossThenDown", "sdk.resource.downThenAcross"] as const)[i]),checked:display.flow===flow,disabled,run:()=>change({flow} )})),
  ]},
  {key:'resource-sort',label:translate(zh, "sdk.sortBy"),icon:'reeflat-arrow-up-wide-narrow',children:[
   ...(['default','name','type'] as const).map((sort,i)=>({key:sort,label:translate(zh, (["sdk.resource.defaultOrder", "sdk.resource.name", "sdk.resource.type"] as const)[i]),checked:display.sort===sort,disabled,run:()=>change({sort})})),
   ...[false,true].map(descending=>({key:String(descending),group:'direction',label:translate(zh, descending ? "sdk.resource.descending" : "sdk.resource.ascending"),checked:display.descending===descending,disabled,run:()=>change({descending})})),
  ]},
 ];
}
export function sortResourceItems<T extends ResourceItem>(items:T[],display:ResourceDisplay,locale:string):T[]{
 if(display.sort==='default')return display.descending?[...items].reverse():items;
 const compare=new Intl.Collator(locale,{numeric:true,sensitivity:'base'}).compare;
 const type=(item:T)=>item.kind==='file'?(item.title.split('.').length>1?item.title.split('.').at(-1)!:''):item.kind;
 return [...items].sort((a,b)=>{const folders=Number(b.kind==='directory')-Number(a.kind==='directory');if(folders)return folders;const order=(display.sort==='type'?compare(type(a),type(b)):0)||compare(a.title,b.title)||compare(a.id,b.id);return display.descending?-order:order;});
}
export function resourceIconPixels(size:number,density:number):number{return [16,24,32,48,64,96,128,192,256].find(value=>value>=size*density)??256;}
export interface ResourceItem{id:string;title:string;uri?:string;kind:'file'|'directory'|'system'|'link'|'application'|'local'}
export const resourceObject=(value:unknown):value is Record<string,unknown>=>!!value&&typeof value==='object'&&!Array.isArray(value);
export async function resourceRead(invoke:Invoke,operation:string,input:Record<string,unknown>={},signal?:AbortSignal):Promise<unknown>{for(let attempt=0;;attempt++){signal?.throwIfAborted();try{const value=await invoke(operation,input);signal?.throwIfAborted();return value;}catch(error){signal?.throwIfAborted();if(attempt>=2||!resourceObject(error)||error.code!=='execution_limit')throw error;await new Promise(resolve=>setTimeout(resolve,150));}}}
export function resourcePNG(value:unknown):string|null{if(value===null)return null;if(!resourceObject(value)||typeof value.pngBase64!=='string'||value.pngBase64.length>10924||value.pngBase64.length%4||!/^iVBORw0KGgo[A-Za-z0-9+/]*={0,2}$/.test(value.pngBase64))throw Error('invalid_resource_icon');return 'data:image/png;base64,'+value.pngBase64;}
type IconRequest={promise:Promise<string|null>;readers:number;started:boolean};
const iconCaches=new WeakMap<Invoke,Map<string,IconRequest>>();
let iconActive=0;const iconQueue:(()=>void)[]=[],iconTurns=new WeakMap<Invoke,Promise<unknown>>();
// A plugin executes one invocation at a time; avoid filling its admission queue with icons.
function queuedIcon(invoke:Invoke,read:()=>Promise<string|null>){const done=(iconTurns.get(invoke)??Promise.resolve()).then(async()=>{if(iconActive>=2)await new Promise<void>(resolve=>iconQueue.push(resolve));iconActive++;try{return await read();}finally{iconActive--;iconQueue.shift()?.();}});iconTurns.set(invoke,done.catch(()=>{}));return done;}
export function ResourceIcon({invoke,operation,id,scope='',input,kind,size,paused=false}:{invoke:Invoke;operation:string;id:string;scope?:string;input?:Record<string,unknown>;kind:ResourceItem['kind'];size?:number;paused?:boolean}){
 const [source,setSource]=useState<string|null>(null),[pixels,setPixels]=useState(0),host=useRef<HTMLSpanElement>(null),key=operation+':'+scope+':'+id+':'+pixels,read=useRef(input);read.current=input;
 useEffect(()=>{const element=host.current;if(!element)return;let density:MediaQueryList;const measure=()=>setPixels(resourceIconPixels(Math.max(element.clientWidth,element.clientHeight,size??0),window.devicePixelRatio||1));const monitor=()=>{density?.removeEventListener('change',monitor);density=matchMedia('(resolution: '+window.devicePixelRatio+'dppx)');density.addEventListener('change',monitor);measure();};const observer=new ResizeObserver(measure);observer.observe(element);monitor();window.addEventListener('resize',measure);return()=>{observer.disconnect();density.removeEventListener('change',monitor);window.removeEventListener('resize',measure);};},[size]);
 useEffect(()=>{
  if(paused||!pixels)return;let live=true;setSource(null);let cache=iconCaches.get(invoke);if(!cache){cache=new Map();iconCaches.set(invoke,cache);}let request=cache.get(key);
  if(!request){const args={...(read.current??{id}),pixelSize:pixels},entry:IconRequest={promise:Promise.resolve(null),readers:0,started:false};entry.promise=queuedIcon(invoke,async()=>{if(!entry.readers)return null;entry.started=true;return resourcePNG(await resourceRead(invoke,operation,args));}).catch(()=>{if(cache!.get(key)===entry)cache!.delete(key);return null;});request=entry;cache.set(key,entry);if(cache.size>256)cache.delete(cache.keys().next().value!);}
  const entry=request;entry.readers++;void entry.promise.then(value=>{if(live)setSource(value);});
  return()=>{live=false;entry.readers--;if(!entry.readers&&!entry.started&&cache!.get(key)===entry)cache!.delete(key);};
 },[invoke,key,pixels,paused]);
 return <span ref={host} className="rf-resource-icon" style={size===undefined?undefined:{width:size,height:size}} aria-hidden="true">{source?<img src={source} width={size} height={size} alt="" draggable={false} onError={()=>setSource(null)}/>:<Icon name={kind==='directory'?'reeflat-files':kind==='link'?'reeflat-link':kind==='system'||kind==='application'||kind==='local'?'reeflat-launcher':'reeflat-notes'} size={size}/>}</span>;
}
export function ResourceButton({label,icon,onClick,disabled=false,pressed}:{label:string;icon:string;onClick:(event:MouseEvent<HTMLButtonElement>)=>void;disabled?:boolean;pressed?:boolean}){return <button type="button" className="rf-resource-tool" aria-label={label} title={label} aria-pressed={pressed} disabled={disabled} onClick={onClick}><Icon name={icon} size={18}/></button>;}
function resourceLink(item:ResourceItem):string|undefined{if(typeof item.uri!=='string'||/[\s\u0000-\u001f\u007f]/.test(item.uri))return;try{const url=new URL(item.uri);if(['http:','https:'].includes(url.protocol)&&url.hostname&&!url.username&&!url.password)return url.href;}catch{}}
export function ResourceGrid({link=false,fitWidth=false,items,selected,onSelect,onOpen,onMenu,icon,disabled=false,label,display=defaultResourceDisplay,locale='en'}:{link?:boolean;fitWidth?:boolean;items:ResourceItem[];selected:string|null;onSelect:(id:string)=>void;onOpen:(item:ResourceItem)=>void;onMenu:(item:ResourceItem,target:HTMLElement,x:number,y:number)=>void;icon:(item:ResourceItem)=>ReactNode;disabled?:boolean;label:string;display?:ResourceDisplay;locale?:string}){
 const grid=useRef<HTMLDivElement>(null),[rows,setRows]=useState(1),ordered=useMemo(()=>sortResourceItems(items,display,locale),[items,display,locale]);
 useEffect(()=>{
  const element=grid.current,viewport=element?.parentElement;
  if(!element||!viewport||display.flow!=='column')return;
  const measure=()=>{
   const style=getComputedStyle(element);
   if(!viewport.clientWidth||style.gridAutoFlow!=='column')return;
   const rowHeight=parseFloat(style.gridAutoRows),rowGap=parseFloat(style.rowGap)||0;
   const blockPadding=parseFloat(style.paddingTop)+parseFloat(style.paddingBottom);
   const visibleRows=Math.max(1,Math.floor((viewport.clientHeight-blockPadding+rowGap)/(rowHeight+rowGap))||1);
   if(!fitWidth){setRows(visibleRows);return;}
   const columnWidth=parseFloat(style.gridTemplateColumns),columnGap=parseFloat(style.columnGap)||0;
   const inlinePadding=parseFloat(style.paddingLeft)+parseFloat(style.paddingRight);
   const available=element.getBoundingClientRect().width-inlinePadding;
   const columns=Math.max(1,Math.floor((available+columnGap)/(columnWidth+columnGap))||1);
   setRows(Math.max(visibleRows,Math.ceil(ordered.length/columns)));
  };
  const observer=new ResizeObserver(measure);
  observer.observe(viewport);observer.observe(element);measure();
  return()=>observer.disconnect();
 },[display.flow,display.iconSize,fitWidth,ordered.length]);
 const menu=(item:ResourceItem,target:HTMLElement)=>{const rect=target.getBoundingClientRect();onMenu(item,target,rect.left,rect.bottom);};
 const key=(event:KeyboardEvent<HTMLElement>,item:ResourceItem,index:number)=>{if(event.key==='ContextMenu'||event.key==='F10'&&event.shiftKey){event.preventDefault();event.stopPropagation();menu(item,event.currentTarget);return;}if(event.key==='Enter'){if(link&&resourceLink(item))return;event.preventDefault();onOpen(item);return;}const column=!!grid.current&&getComputedStyle(grid.current).gridAutoFlow==='column',columns=Math.max(1,grid.current?getComputedStyle(grid.current).gridTemplateColumns.split(' ').length:1);if(column&&(event.key==='ArrowDown'&&index%rows===rows-1||event.key==='ArrowUp'&&index%rows===0)||!column&&(event.key==='ArrowRight'&&index%columns===columns-1||event.key==='ArrowLeft'&&index%columns===0)){event.preventDefault();return;}const next=event.key==='ArrowRight'?index+(column?rows:1):event.key==='ArrowLeft'?index-(column?rows:1):event.key==='ArrowDown'?index+(column?1:columns):event.key==='ArrowUp'?index-(column?1:columns):event.key==='Home'?0:event.key==='End'?ordered.length-1:-1;if(next>=0){event.preventDefault();const at=Math.min(ordered.length-1,next);onSelect(ordered[at].id);grid.current?.querySelectorAll<HTMLElement>('.rf-resource-tile')[at]?.focus();}};
 return <div ref={grid} className="rf-resource-grid" role="listbox" aria-label={label} data-flow={display.flow} data-fit-width={fitWidth||undefined} data-size={display.iconSize} style={{'--rf-resource-scale':display.iconSize==='small'?2/3:display.iconSize==='large'?4/3:1,'--rf-resource-rows':rows} as CSSProperties}>{ordered.map((item,index)=>{const href=link?resourceLink(item):undefined,Tile=href?'a':'button';return <Tile href={disabled?undefined:href} target={href?'_blank':undefined} rel={href?'noopener noreferrer':undefined} type={href?undefined:'button'} role="option" aria-selected={selected===item.id} key={item.id} className="rf-resource-tile" data-selected={selected===item.id||undefined} aria-label={item.title} title={item.title} disabled={disabled} tabIndex={selected?selected===item.id?0:-1:index===0?0:-1} onFocus={()=>onSelect(item.id)} onClick={event=>{if(disabled){event.preventDefault();return;}onSelect(item.id);}} onDoubleClick={()=>{if(!href)onOpen(item);}} onKeyDown={event=>key(event,item,index)} onContextMenu={event=>{event.preventDefault();event.stopPropagation();onSelect(item.id);onMenu(item,event.currentTarget,event.clientX,event.clientY);}}>{icon(item)}<span>{item.title}</span></Tile>;})}</div>;
}
