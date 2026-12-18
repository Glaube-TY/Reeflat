import {useLayoutEffect,useMemo,useRef,useState} from 'react';
import {translate} from '../../../packages/i18n/messages.mts';
import {Icon} from '../../../sdk/plugin/icons-react';
import {nativeInvoke,type PluginRow} from './native';
import {PluginAppIcon} from './PluginAppIcon';
import {exhausted,matchEntries,searchBatch,type SearchGroup,type SearchItem,type SearchPage,type SearchRoute,type SearchSource} from './mobile-search';
import './mobile-search.css';

type Locale='zh'|'en';
type Entry={route:string;title:{zh:string;en:string};iconKey:string;moduleKey:string;viewKey:string;row:PluginRow};
type Source=SearchSource&{installationId:string;name:string;enabled:boolean;defaultEnabled:boolean;body:boolean};
type Props={
 locale:Locale;entries:Entry[];favorites:string[];records:PluginRow[];visible:boolean;covered:boolean;
 onBack:()=>void;onEntry:(route:string)=>Promise<void>;onResult:(route:SearchRoute)=>Promise<void>;
 onExtensions:()=>void;refresh:()=>Promise<void>;
};

function catalog(records:PluginRow[],locale:Locale){
 return records.flatMap(row=>{
  if(!row.installed||!row.enabled||!row.registered||row.available===false||row.issue)return [];
  return (row.searchSources??[]).filter(source=>source.state).map(source=>({
   context:row.context,installationId:row.installationId,revision:row.revision,
   pluginKey:row.key,sourceKey:source.key,state:source.state,enabled:source.enabled,defaultEnabled:source.defaultEnabled,
   name:row.searchSources!.length>1?row.name[locale]+' · '+source.key:row.name[locale],body:source.fields.includes('body'),
  }));
 }).sort((a,b)=>Number(b.defaultEnabled)-Number(a.defaultEnabled)||Number(b.body)-Number(a.body));
}

function identify({pluginKey,sourceKey,state}:SearchSource){
 return {pluginKey,sourceKey,state};
}

function highlight(label:string,term:string){
 const index=label.toLowerCase().indexOf(term.toLowerCase());
 if(!term||index<0)return label;
 return <>{label.slice(0,index)}<mark>{label.slice(index,index+term.length)}</mark>{label.slice(index+term.length)}</>;
}

export function MobileSearch({locale,entries,favorites,records,visible,covered,onBack,onEntry,onResult,onExtensions,refresh}:Props){
 const input=useRef<HTMLInputElement>(null),scroll=useRef<HTMLDivElement>(null);
 const [text,setText]=useState(''),[composing,setComposing]=useState(false);
 const [groups,setGroups]=useState(new Map<SearchSource,SearchGroup>());
 const [pending,setPending]=useState(false),[error,setError]=useState(false);
 const batch=useRef<ReturnType<typeof searchBatch>>(undefined);
 const signature=JSON.stringify(catalog(records,locale));
 const sources=useMemo(()=>JSON.parse(signature) as Source[],[signature]);
 const query=text.trim();
 const rows=entries.map(entry=>{
  const {row}=entry;
  const labels=[entry.title.zh,entry.title.en,entry.moduleKey];
  if(row.defaultViewKey===entry.viewKey)labels.push(row.name.zh,row.name.en);
  return {...entry,labels};
 });
 const matches=query?matchEntries(rows,query):[...new Set([...favorites,...entries.map(e=>e.route)])]
  .flatMap(route=>rows.find(e=>e.route===route)??[]).slice(0,5);
 const [expanded,setExpanded]=useState(false);
 const enabled=sources.filter(source=>source.enabled);
 const optional=sources.filter(source=>!source.defaultEnabled);
 const active=useRef(true);
 const anchor=useRef<HTMLButtonElement|null>(null);
 useLayoutEffect(()=>{
  if(!visible||covered||pending||!anchor.current)return;
  const target=anchor.current;
  anchor.current=null;
  const hit=target.dataset.searchId;
  const replacement=hit?scroll.current?.querySelector<HTMLButtonElement>('[data-search-id="'+CSS.escape(hit)+'"]'):null;
  (target.isConnected?target:replacement??input.current)?.focus({preventScroll:true});
 },[visible,covered,pending]);
 useLayoutEffect(()=>{
  active.current=true;
  if(visible&&!covered)input.current?.focus({preventScroll:true});
  return ()=>{active.current=false;};
 },[]);
 useLayoutEffect(()=>{
  batch.current=undefined;
  anchor.current=null;
  setGroups(new Map());setError(false);setExpanded(false);
  if(scroll.current)scroll.current.scrollTop=0;
  if(!query||composing||!enabled.length)return;
  const current=searchBatch(enabled,query,locale,
   (request,signal)=>nativeInvoke<SearchPage>('platform.search.query',request,signal),
   (source,result)=>setGroups(previous=>new Map(previous).set(source,result)));
  batch.current=current;
  return ()=>current.close();
 },[text,locale,sources,composing]);
 useLayoutEffect(()=>{
  const sync=()=>batch.current?.setPaused(!visible||covered||document.hidden);
  sync();
  document.addEventListener('visibilitychange',sync);
  return ()=>document.removeEventListener('visibilitychange',sync);
 },[visible,covered,text,locale,sources,composing]);
 const run=async(action:()=>Promise<void>)=>{
  if(pending)return;
  setPending(true);setError(false);
  try{await action();}
  catch{if(active.current)setError(true);}
  finally{if(active.current)setPending(false);}
 };
 const resolve=(source:Source,item:SearchItem)=>run(async()=>{
  const current=batch.current;
  const route=await nativeInvoke<SearchRoute>('platform.search.resolve',{...identify(source),query,locale,entityId:item.id,version:item.version});
  if(active.current&&current===batch.current)await onResult(route);
 });
 const toggle=(source:Source)=>run(async()=>{
  await nativeInvoke('platform.search.enable',{...identify(source),enabled:!source.enabled});
  await refresh();
 });
 const noMatches=!!query&&!composing&&!matches.length&&enabled.every(source=>exhausted(groups.get(source)));
 const label=translate(locale,'workbench.mobileSearch');
 return <section data-rf-ui="mobile-page" data-compact="true" data-rf-part="mobile-search" hidden={!visible} inert={covered||!visible||undefined} aria-label={label}>
  <div data-rf-part="mobile-page-base">
   <header data-rf-ui="mobile-page-header">
    <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={pending} aria-label={translate(locale,'workbench.mobileBackTo',[translate(locale,'workbench.mobileHome')])} onClick={onBack}><Icon name="reeflat-chevron-left"/></button>
    <div data-rf-part="search-field">
     <Icon name="reeflat-search"/>
     <input ref={input} type="text" inputMode="search" enterKeyHint="search" autoComplete="off" autoCapitalize="none" spellCheck={false} maxLength={256}
      aria-label={label} placeholder={label} value={text} readOnly={pending}
      onCompositionStart={()=>setComposing(true)}
      onCompositionEnd={event=>{setText(event.currentTarget.value);setComposing(false);}}
      onChange={event=>setText(event.currentTarget.value)}
      onKeyDown={event=>{
       if(composing||event.nativeEvent.isComposing||event.keyCode===229)return;
       if(event.key==='Enter'){event.preventDefault();batch.current?.start();input.current?.blur();}
       if(event.key==='Escape'&&!event.nativeEvent.isComposing&&!event.repeat){event.preventDefault();onBack();}
      }}/>
     {text&&<button type="button" data-rf-variant="ghost" data-rf-size="icon" aria-label={translate(locale,'search.clear')} disabled={pending} onClick={()=>{setText('');setComposing(false);input.current?.focus();}}><Icon name="reeflat-close"/></button>}
    </div>
   </header>
   {error&&<p data-rf-part="search-message" role="alert">{translate(locale,'search.unavailable')}</p>}
   <div data-rf-part="search-results" ref={scroll} onClickCapture={event=>{
    if(event.target instanceof Element)anchor.current=event.target.closest('button');
   }}>
    {matches.length>0&&<section data-search-group="entries">
     <h2>{translate(locale,query?'search.entries':'search.common')}</h2>
     <ul data-rf-ui="mobile-settings-group">
      {matches.slice(0,expanded?matches.length:5).map(entry=><li key={entry.route}>
       <button type="button" data-rf-variant="ghost" data-search-route={entry.route} disabled={pending} onClick={()=>void run(()=>onEntry(entry.route))}>
        <PluginAppIcon row={entry.row} iconKey={entry.iconKey}/><span>{highlight(entry.title[locale],query)}</span><Icon name="reeflat-chevron-right"/>
       </button>
      </li>)}
      {!expanded&&matches.length>5&&<li><button type="button" data-rf-variant="text" onClick={()=>setExpanded(true)}>{translate(locale,'search.more')}</button></li>}
     </ul>
    </section>}
    {query&&!composing&&enabled.map(source=>{
     const group=groups.get(source);
     if(!group||exhausted(group))return null;
     return <section key={source.installationId+'/'+source.sourceKey} data-search-group={source.sourceKey} aria-busy={group.loading}>
      <h2>{source.name}</h2>
      <ul data-rf-ui="mobile-settings-group">
       {group.items.slice(0,group.visible).map(item=><li key={item.id}>
        <button type="button" data-rf-variant="ghost" data-hit={item.field} data-search-id={source.pluginKey+'/'+source.sourceKey+'/'+item.id} disabled={pending} onClick={()=>void resolve(source,item)}>
         <span>{highlight(item.title,query)}
          {(item.snippet||source.body)&&<small>{source.body&&translate(locale,item.field==='body'?'search.body':'search.title')}{source.body&&item.snippet?' · ':''}{item.snippet&&highlight(item.snippet,query)}</small>}
         </span>
         <Icon name="reeflat-chevron-right"/>
        </button>
       </li>)}
       {group.loading?<li role="status">{translate(locale,'search.loading')}</li>:
        group.failed||group.incomplete||group.cursor||group.items.length>group.visible?<li>
         {group.failed&&<span role="status">{translate(locale,group.blocked?'search.unavailable':'search.failed')}</span>}
         {!group.blocked&&<button type="button" data-rf-variant="text" disabled={pending} onClick={()=>batch.current?.more(source)}>{translate(locale,group.failed?'workbench.retry':group.incomplete?'search.continue':'search.more')}</button>}
        </li>:null}
      </ul>
     </section>;
    })}
    {noMatches&&entries.length>0&&<p role="status">{translate(locale,'search.noMatches')}</p>}
    {!entries.length&&<p role="status">{translate(locale,'search.empty')}</p>}
    {!entries.length&&<button type="button" data-rf-variant="text" onClick={onExtensions}>{translate(locale,'workbench.mobileExtensions')}</button>}
    {!query&&optional.length>0&&<section>
     <h2>{translate(locale,'search.sources')}</h2>
     <ul data-rf-ui="mobile-settings-group">{optional.map(source=><li key={source.installationId+'/'+source.sourceKey}>
      <label>{source.name}<input type="checkbox" role="switch" checked={source.enabled} disabled={pending} onChange={()=>void toggle(source)}/></label>
     </li>)}</ul>
    </section>}
   </div>
  </div>
 </section>;
}
