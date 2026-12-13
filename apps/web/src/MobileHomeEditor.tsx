import {useEffect,useRef,useState,type PointerEvent as ReactPointerEvent,type KeyboardEvent} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react';
import {bindBackNavigation} from '../../../sdk/plugin/gestures.js';
import {mobilePressFeedback} from '../../../sdk/plugin/page-react';
import {confirm} from '../../../sdk/plugin/ui.js';
import {createHome,homeId,homeSizeError,type HomeCandidate,type HomeCard,type HomeLayout} from './mobile-home';
import type {PluginRow} from './native';
import './mobile-home-editor.css';

type Locale='zh'|'en';
type View=PluginRow['views'][number];
type Catalog=Map<string,View>;
const areas=['icons','cards','tabs'] as const;
type Area=typeof areas[number];
interface Props {
 covered?:boolean;
 locale:Locale;records:PluginRow[];value:HomeLayout;candidates:HomeCandidate[];
 remoteChanged:boolean;busy:boolean;uncertain:boolean;waiting:boolean;error:string;
 onChange:(draft:HomeLayout)=>void;onSubmit:()=>void;onRefresh:()=>void;onCancel:()=>void;
}

function homeCatalog(records:PluginRow[]){
 const entries:Catalog=new Map();
 for(const row of records){
  if(!row.installed||!row.enabled||!row.registered||row.issue||row.available===false)continue;
  for(const view of row.views){
   if(view.available===false)continue;
   if(view.role==='primary'?view.hosts.includes('mobilePage'):view.hosts.includes('mobileBento')&&view.bento){
    entries.set(row.key+'/'+view.key,view);
   }
  }
 }
 return entries;
}

function title(catalog:Catalog,key:string,locale:Locale){
 return catalog.get(key)?.title[locale]??key+translate(locale,'workbench.unavailable');
}

function describe(layout:HomeLayout,area:Area,catalog:Catalog,locale:Locale,showIds:boolean){
 const items=area==='cards'?layout.cards.map(card=>{
  const fields=catalog.get(card.view)?.bento?.options;
  const options=Object.entries(card.options??{}).map(([key,value])=>(fields?.find(field=>field.key===key)?.label[locale]??key)+' '+value);
  return [title(catalog,card.view,locale),card.size,...options,...(showIds?['#'+card.id.slice(-6)]:[])].join(' ');
 }):layout[area].map(key=>title(catalog,key,locale));
 return items.join(' · ')||translate(locale,'mobileHome.empty');
}

function CompareLayouts({candidates,selected,catalog,locale,disabled,choose,adjust}:{
 candidates:HomeCandidate[];selected?:string;catalog:Catalog;locale:Locale;disabled:boolean;
 choose:(version:HomeCandidate)=>void;adjust:()=>void;
}){
 const differences=areas.filter(area=>new Set(candidates.map(candidate=>JSON.stringify(candidate.value[area]))).size>1);
 const showIds=differences.includes('cards')&&new Set(candidates.map(candidate=>describe(candidate.value,'cards',catalog,locale,false))).size===1;
 return <fieldset data-rf-part="home-versions" disabled={disabled}>
  <legend>{translate(locale,'mobileHome.choose')}</legend>
  {candidates.map(({head,value},index)=><label key={head} data-rf-part="home-version" data-selected={head===selected||undefined}>
   <span><input type="radio" name="home-version" checked={head===selected} onChange={()=>choose(candidates[index])}/>
    {translate(locale,'mobileHome.version',[index+1])}
   </span>
   {areas.map(area=><span key={area} data-changed={differences.includes(area)||undefined}>
    <strong>{translate(locale,`mobileHome.${area}`)}{differences.includes(area)&&<small>{translate(locale,'mobileHome.different')}</small>}</strong>
    <span>{describe(value,area,catalog,locale,showIds)}</span>
   </span>)}
  </label>)}
  <button type="button" data-rf-variant="text" disabled={!selected} onClick={adjust}>{translate(locale,'mobileHome.adjust')}</button>
 </fieldset>;
}

function reorder<T>(items:T[],from:number,to:number){
 const next=[...items];
 next.splice(to,0,...next.splice(from,1));
 return next;
}

function useReorder(move:(from:number,to:number)=>void,locked:boolean){
 const release=useRef<(commit?:boolean)=>void>(()=>{});
 useEffect(()=>()=>release.current(),[locked]);
 return (index:number)=>({
  onPointerDown(event:ReactPointerEvent<HTMLButtonElement>){
   if(locked||event.button!==0||!event.isPrimary)return;
   const grip=event.currentTarget,row=grip.closest('li'),pane=grip.closest<HTMLElement>('[data-rf-part=home-editor-scroll]');
   if(!row||!row.parentElement||!pane)return;
   release.current();
   const rows=[...row.parentElement.children] as HTMLElement[],start=event.clientY,baseline=pane.scrollTop;
   let y=start,armed=false,target=index,frame=0;
   const unbind=bindBackNavigation(grip,()=>release.current(),()=>true);
   grip.setPointerCapture(event.pointerId);
   const follow=()=>{
    frame=0;
    const {top,bottom}=pane.getBoundingClientRect();
    const step=y<top+44?-8:y>bottom-44?8:0;
    const before=pane.scrollTop;
    pane.scrollTop+=step;
    if(before!==pane.scrollTop)frame=requestAnimationFrame(follow);
    row.style.setProperty('--home-offset',y-start+pane.scrollTop-baseline+'px');
    let next=index;
    rows.forEach((item,position)=>{
     if(position===index)return;
     const bounds=item.getBoundingClientRect();
     if(position<index&&y<=bounds.bottom-12)next=Math.min(next,position);
     if(position>index&&y>=bounds.top+12)next=position;
    });
    if(next===target)return;
    delete rows[target].dataset.insert;
    target=next;
    if(target!==index)rows[target].dataset.insert=target<index?'before':'after';
   };
   const hold=window.setTimeout(()=>{
    armed=true;row.dataset.dragging='true';
   },event.pointerType==='mouse'?0:300);
   const track=(pointer:PointerEvent)=>{
    if(pointer.pointerId!==event.pointerId)return;
    y=pointer.clientY;
    if(!armed){if(Math.abs(y-start)>8)release.current();return;}
    if(!frame)frame=requestAnimationFrame(follow);
   };
   grip.addEventListener('pointermove',track);
   release.current=(commit=false)=>{
    release.current=()=>{};
    unbind();window.clearTimeout(hold);
    if(armed&&commit&&frame){cancelAnimationFrame(frame);follow();}
    cancelAnimationFrame(frame);
    grip.removeEventListener('pointermove',track);
    row.style.removeProperty('--home-offset');
    delete row.dataset.dragging;
    delete rows[target].dataset.insert;
    if(grip.hasPointerCapture(event.pointerId))grip.releasePointerCapture(event.pointerId);
    if(commit&&armed&&target!==index)move(index,target);
   };
  },
  onPointerCancel:()=>release.current(),
  onLostPointerCapture:()=>release.current(),
  onPointerUp:()=>release.current(true),
  onKeyDown(event:KeyboardEvent){
   if(event.key==='Escape'&&event.currentTarget.closest('[data-dragging]')){event.preventDefault();release.current();}
   if(event.key==='ArrowUp'||event.key==='ArrowDown'){
    event.preventDefault();release.current();move(index,index+(event.key==='ArrowUp'?-1:1));
   }
  },
 });
}

function CardFields({card,view,locale,locked,change}:{
 card:HomeCard;view:View;locale:Locale;locked:boolean;change:(card:HomeCard)=>void;
}){
 const bento=view.bento;
 if(!bento)return null;
 const update=(key:string,text:string)=>{
  const {options,...base}=card,next={...options};
  if(text)next[key]=text;
  else delete next[key];
  change(Object.keys(next).length?{...base,options:next}:base);
 };
 return <div data-rf-part="home-card-fields">
  <div data-rf-ui="segmented" role="group" aria-label={translate(locale,'mobileHome.width')}>
   {(['S','W'] as const).map(size=><button key={size} type="button" aria-pressed={card.size===size}
    disabled={locked||!bento.sizes.includes(size)} onClick={()=>{if(card.size!==size)change({...card,size});}}>
    {translate(locale,size==='S'?'mobileHome.small':'mobileHome.wide')}
   </button>)}
  </div>
  {bento.options?.map(field=>{
   const content=card.options?.[field.key]??'',count=Array.from(content).length,invalid=count>field.maxLength;
   return <label key={field.key}>
    <span>{field.label[locale]}</span>
    <input value={content} disabled={locked} autoComplete="off" aria-invalid={invalid||undefined} data-option={field.key}
     onChange={event=>update(field.key,event.currentTarget.value)}/>
    {invalid&&<small role="alert">{translate(locale,'mobileHome.fieldLimit',[field.label[locale],field.maxLength])}</small>}
   </label>;
  })}
 </div>;
}

function LayoutSection({area,catalog,value,locale,locked,onChange,invalidCard}:{
 area:Area;catalog:Catalog;value:HomeLayout;locale:Locale;locked:boolean;invalidCard?:string;
 onChange:(draft:HomeLayout)=>void;
}){
 const [announcement,announce]=useState('');
 const list=useRef<HTMLOListElement>(null);
 const rows:{id:string;key:string;card?:HomeCard}[]=area==='cards'?value.cards.map(card=>({id:card.id,key:card.view,card})):value[area].map(key=>({id:key,key}));
 const limit=area==='icons'?9:area==='tabs'?3:undefined;
 const full=!!limit&&rows.length>=limit;
 const available=[...catalog].filter(([key,view])=>area==='cards'
  ?view.role==='secondary'&&view.bento&&(view.maxInstances===null||rows.filter(row=>row.key===key).length<view.maxInstances)
  :view.role==='primary'&&!value[area].includes(key));
 const move=(from:number,to:number)=>{
  if(locked||to<0||to>=rows.length||from===to)return;
  if(area==='cards')onChange({...value,cards:reorder(value.cards,from,to)});
  else onChange({...value,[area]:reorder(value[area],from,to)});
  announce(translate(locale,'mobileHome.moved',[title(catalog,rows[from].key,locale),to+1]));
  requestAnimationFrame(()=>list.current?.children[to]?.scrollIntoView({block:'nearest'}));
 };
 const grip=useReorder(move,locked);
 const remove=(index:number)=>{
  if(area==='cards')onChange({...value,cards:value.cards.filter((_,position)=>position!==index)});
  else onChange({...value,[area]:value[area].filter((_,position)=>position!==index)});
 };
 const add=(key:string,view:View)=>{
  if(locked||full)return;
  if(area==='cards'){
   if(!view.bento)return;
   onChange({...value,cards:[...value.cards,{id:homeId(),view:key,size:view.bento.defaultSize}]});
  }else onChange({...value,[area]:[...value[area],key]});
  requestAnimationFrame(()=>list.current?.lastElementChild?.scrollIntoView({block:'nearest'}));
 };
 const label=translate(locale,`mobileHome.${area}`);
 return <>
  <h3 data-rf-part="home-group-label">{label}<span>{rows.length}{limit?' / '+limit:''}</span></h3>
  <span role="status" data-rf-part="home-announcement">{announcement}</span>
  {rows.length===0?<p data-rf-part="home-empty">{translate(locale,'mobileHome.empty')}</p>:
   <ol data-rf-ui="mobile-settings-group" data-rf-part="home-order" aria-label={label} ref={list}>
    {rows.map(({id,key,card},index)=>{
     const name=title(catalog,key,locale),view=catalog.get(key);
     return <li key={id} data-item-id={id} data-invalid={id===invalidCard||undefined}>
      <div data-rf-part="home-order-row">
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-part="home-grip" aria-label={translate(locale,'mobileHome.drag',[name])}
        disabled={locked||rows.length===1} aria-keyshortcuts="ArrowUp ArrowDown" onContextMenu={event=>event.preventDefault()} {...grip(index)}><Icon name="reeflat-grip"/></button>
       <span data-rf-part="home-item-name"><Icon name={view?.iconKey??'reeflat-component'}/>{name}</span>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-move="up" aria-label={translate(locale,'workbench.moveUp')+name} disabled={locked||index===0} onClick={()=>move(index,index-1)}><Icon name="reeflat-chevron-up"/></button>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-move="down" aria-label={translate(locale,'workbench.moveDown')+name} disabled={locked||index===rows.length-1} onClick={()=>move(index,index+1)}><Icon name="reeflat-chevron-down"/></button>
       <button type="button" data-rf-variant="ghost" data-rf-size="icon" data-rf-part="home-remove" aria-label={translate(locale,'mobileHome.remove',[name])} disabled={locked} onClick={()=>remove(index)}><Icon name="reeflat-minus"/></button>
      </div>
      {card&&view&&<CardFields card={card} view={view} locale={locale} locked={locked}
       change={next=>onChange({...value,cards:value.cards.map(item=>item.id===id?next:item)})}/>}
     </li>;
    })}
   </ol>}
  {!full&&<><h3 data-rf-part="home-group-label">{translate(locale,area==='cards'?'mobileHome.addCard':'mobileHome.addEntry')}</h3>
   {available.length?<ul data-rf-ui="mobile-settings-group" data-rf-part="home-add">
    {available.map(([key,view])=><li key={key}><button type="button" data-rf-variant="ghost" disabled={locked} data-view-key={key} onClick={()=>add(key,view)}>
     <Icon name={view.iconKey}/><span data-rf-part="setting-label">{view.title[locale]}</span><Icon name="reeflat-add"/>
    </button></li>)}
   </ul>:<p data-rf-part="home-empty">{translate(locale,'mobileHome.noComponents')}</p>}
  </>}
 </>;
}

export function MobileHomeEditor(props:Props){
 const heads=props.candidates.map(candidate=>candidate.head).sort().join('|');
 return <Editor key={heads} {...props}/>;
}

function Editor({covered,locale,records,value,candidates,remoteChanged,busy,uncertain,waiting,error,onChange,onSubmit,onRefresh,onCancel}:Props){
 const pane=useRef<HTMLDivElement>(null);
 const [area,setArea]=useState<Area>('cards'),[selected,setSelected]=useState<string>(),[manual,setManual]=useState(false);
 const catalog=homeCatalog(records),selectedVersion=candidates.find(candidate=>candidate.head===selected);
 const conflict=candidates.length>0,comparing=conflict&&!manual,locked=busy||uncertain;
 const sizeError=homeSizeError(value);
 const invalid=value.cards.findIndex(card=>sizeError?card.id===sizeError:catalog.get(card.view)?.bento?.options?.some(field=>Array.from(card.options?.[field.key]??'').length>field.maxLength));
 const canSubmit=!locked&&!waiting&&!remoteChanged&&(!conflict||!!selectedVersion)&&!sizeError&&invalid<0;
 const status=uncertain?'mobileHome.uncertain':remoteChanged?'mobileHome.updated':waiting?'mobileHome.pending':undefined;
 const switchArea=(next:Area)=>{
  if(next!==area){setArea(next);pane.current?.scrollTo(0,0);}
 };
 const locate=()=>{
  if(conflict)setManual(true);
  switchArea('cards');
  requestAnimationFrame(()=>pane.current?.querySelector('[data-invalid]')?.scrollIntoView({block:'center'}));
 };
 const reset=async(clear:boolean)=>{
  const label=translate(locale,clear?'mobileHome.clear':'mobileHome.restore');
  if(!await confirm({label,message:translate(locale,clear?'mobileHome.clearPrompt':'mobileHome.restorePrompt'),confirmLabel:label,cancelLabel:translate(locale,'settings.cancel'),tone:'danger'}))return;
  onChange(clear?{schema:1,icons:[],cards:[],tabs:[]}:createHome());
  pane.current?.scrollTo(0,0);
 };
 const compare=async()=>{
  if(!selectedVersion)return;
  if(JSON.stringify(selectedVersion.value)!==JSON.stringify(value)){
   const label=translate(locale,'mobileHome.compare');
   if(!await confirm({label,message:translate(locale,'mobileHome.discardAdjust'),confirmLabel:label,cancelLabel:translate(locale,'settings.cancel'),tone:'danger'}))return;
   onChange(selectedVersion.value);
  }
  setManual(false);
 };
 return <section {...mobilePressFeedback} data-rf-ui="mobile-page" data-rf-part="mobile-home-editor" inert={covered||undefined} data-compact="true" aria-labelledby="home-editor-title">
  <div data-rf-part="mobile-page-base">
   <header data-rf-ui="mobile-page-header">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(locale,'workbench.mobileBack')} disabled={locked} onClick={onCancel}><Icon name="reeflat-chevron-left"/></button>
    <h2 id="home-editor-title">{translate(locale,comparing?'mobileHome.conflict':'mobileHome.edit')}</h2>
    <button type="button" data-rf-part="home-save" data-rf-variant="text" disabled={!canSubmit} onClick={onSubmit}>{translate(locale,comparing?'mobileHome.keep':'mobileHome.save')}</button>
   </header>
   {(status||error)&&<div data-rf-part="home-editor-status" role="status">
    <div>{status&&<p>{translate(locale,status)}</p>}{error&&<p>{error}</p>}</div>
    {status&&<button type="button" data-rf-variant="text" disabled={busy} onClick={onRefresh}>{translate(locale,uncertain?'workbench.checkState2':'workbench.refresh')}</button>}
   </div>}
   {(sizeError||invalid>=0&&area!=='cards')&&!comparing&&<div data-rf-part="home-editor-status" role="alert">
    <p>{invalid>=0?translate(locale,sizeError?'mobileHome.cardOverSize':'mobileHome.invalidCard',[invalid+1]):translate(locale,'mobileHome.overSize')}</p>
    {invalid>=0&&<button type="button" data-rf-variant="text" disabled={locked} onClick={locate}>{translate(locale,'mobileHome.locate')}</button>}
   </div>}
   {!comparing&&<div data-rf-ui="segmented" role="group" data-rf-part="home-sections" aria-label={translate(locale,'mobileHome.area')}>
    {areas.map(section=><button key={section} type="button" data-section={section} aria-pressed={area===section} disabled={locked} onClick={()=>switchArea(section)}>
     {translate(locale,`mobileHome.${section}`)}
    </button>)}
   </div>}
   <div ref={pane} data-rf-part="home-editor-scroll">
    {comparing?<CompareLayouts candidates={candidates} catalog={catalog} locale={locale} disabled={locked} selected={selected}
     choose={candidate=>{setSelected(candidate.head);onChange(candidate.value);}} adjust={()=>{setManual(true);pane.current?.scrollTo(0,0);}}/>:
    <>
     {conflict&&<button type="button" data-rf-variant="text" disabled={locked} onClick={()=>void compare()}>{translate(locale,'mobileHome.compare')}</button>}
     <LayoutSection key={area} area={area} locale={locale} catalog={catalog} locked={locked} value={value} onChange={onChange} invalidCard={value.cards[invalid]?.id}/>
     <div data-rf-part="home-layout-actions">
      <button type="button" data-rf-variant="text" disabled={locked||!areas.some(key=>value[key].length)} onClick={()=>void reset(true)}>{translate(locale,'mobileHome.clear')}</button>
      <button type="button" data-rf-variant="text" disabled={locked} onClick={()=>void reset(false)}>{translate(locale,'mobileHome.restore')}</button>
     </div>
    </>}
   </div>
  </div>
 </section>;
}
