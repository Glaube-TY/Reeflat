import {useEffect,useImperativeHandle,useMemo,useRef,useState,type KeyboardEvent,type RefObject} from 'react';
import {isReeflatId} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {Icon} from '../../../sdk/plugin/icons-react';
import type {AssistantBridge,AssistantReference} from '../../../sdk/plugin/assistant-react';
import {translate} from '../i18n/messages.mts';
import type {AgentLocale,AgentPlugin} from './types';
import {compactCommand} from './ContextMeter';
import './composer-tools.css';

const referenceSources=['notes','tasks','journal','capsules'];
const fileTypes='.png,.jpg,.jpeg,.gif,.txt,.md,.markdown,.csv,.json,.log,text/plain,text/markdown';
type ReferencePage={items:AssistantReference[];nextCursor?:string;indexCursor?:string};
type ReferenceResults=ReferencePage&{key:string;busy:boolean;failed?:boolean};
export type ComposerMarker={text:string;offset:number;symbol:'@'|'/'};
export type ComposerControl={openForMarker(marker:ComposerMarker):void};

export function withoutComposerMarker(text:string,marker?:ComposerMarker){
 return marker?.text===text&&text.charAt(marker.offset)===marker.symbol
  ? text.slice(0,marker.offset)+text.slice(marker.offset+1)
  : text;
}

function navigateChoices(event:KeyboardEvent,choices:HTMLDivElement|null,search?:HTMLInputElement|null){
 if(event.nativeEvent.isComposing||event.keyCode===229||!choices)return;
 const options=Array.from(choices.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
 const target=event.target as HTMLElement;
 if(!options.length||target!==search&&!options.includes(target as HTMLButtonElement))return;
 if(event.key==='Enter'&&target===search){
  event.preventDefault();options[0].click();return;
 }
 if(event.key!=='ArrowDown'&&event.key!=='ArrowUp')return;
 event.preventDefault();
 const position=options.indexOf(target as HTMLButtonElement);
 if(event.key==='ArrowUp'&&position===0&&search){search.focus();return;}
 const next=event.key==='ArrowDown'?(position+1)%options.length:
  position<=0?options.length-1:position-1;
 options[next].focus();
}

function ReferenceChoices({locale,plugins,request,references,onPick}:{locale:AgentLocale;plugins:AgentPlugin[];request:AssistantBridge['request'];references:AssistantReference[];onPick:(reference:AssistantReference)=>void}){
 const zh=locale==='zh';
 const sources=useMemo(()=>referenceSources.flatMap(key=>plugins.filter(plugin=>plugin.key===key&&plugin.grant!=='none')),[plugins]);
 const [source,setSource]=useState(sources[0]?.key??''),[query,setQuery]=useState('');
 const searchBox=useRef<HTMLInputElement>(null),choices=useRef<HTMLDivElement>(null),sequence=useRef(0);
 const pluginKey=sources.some(plugin=>plugin.key===source)?source:sources[0]?.key??'';
 const searchKey=JSON.stringify([pluginKey,query.trim()]);
 const [results,setResults]=useState<ReferenceResults>();
 const current=results?.key===searchKey?results:undefined;
 const selected=new Set(references.map(reference=>reference.pluginKey+'/'+reference.entityId));

 async function load(previous?:ReferenceResults){
  if(!pluginKey)return;
  const requestSequence=++sequence.current;
  const items=previous?.items??[];
  setResults({key:searchKey,items,busy:true});
  const input={pluginKey,query:query.trim(),cursor:previous?.nextCursor,indexCursor:previous?.indexCursor};
  try{
   let page=await request<ReferencePage>('references.search',input);
   for(let pageCount=0;page.indexCursor&&pageCount<7&&sequence.current===requestSequence;pageCount++){
    page=await request<ReferencePage>('references.search',{pluginKey,query:input.query,indexCursor:page.indexCursor});
   }
   if(sequence.current!==requestSequence)return;
   const appended=new Map(items.map(item=>[item.entityId,item]));
   for(const item of page.items){
    if(item.pluginKey===pluginKey&&isReeflatId(item.entityId)&&typeof item.title==='string')appended.set(item.entityId,item);
   }
   setResults({...page,key:searchKey,items:[...appended.values()],busy:false});
  }catch{
   if(sequence.current===requestSequence)setResults({key:searchKey,items,busy:false,failed:true});
  }
 }

 useEffect(()=>{
  const debounce=setTimeout(()=>void load(),query.trim()?160:0);
  return()=>{clearTimeout(debounce);sequence.current++;};
 },[request,searchKey]);

 if(!sources.length)return <p role="status" className="assistant-muted">{translate(zh,'assistant.noReferenceAccess')}</p>;
 return <div className="assistant-reference-picker" onKeyDown={event=>navigateChoices(event,choices.current,searchBox.current)}>
  <div className="assistant-reference-sources" role="group" aria-label={translate(zh,'assistant.referenceSource')}>
   {sources.map(plugin=><button key={plugin.key} type="button" data-rf-variant="ghost" aria-pressed={plugin.key===pluginKey} onClick={()=>setSource(plugin.key)}>{plugin.name[locale]}</button>)}
  </div>
  <input ref={searchBox} type="search" data-assistant-reference-search aria-label={translate(zh,'assistant.searchReferences')} placeholder={translate(zh,'assistant.searchReferences')} value={query} maxLength={160} onChange={event=>setQuery(event.target.value)}/>
  <div className="assistant-picker-options" ref={choices} aria-busy={!current||current.busy}>
   {current?.items.map(item=><button key={item.entityId} type="button" data-rf-variant="ghost" disabled={selected.has(pluginKey+'/'+item.entityId)} onClick={()=>onPick(item)}>{item.title}</button>)}
  </div>
  {(!current||current.busy)&&<p role="status" className="assistant-muted">{translate(zh,'assistant.searchingReferences')}</p>}
  {current?.failed&&<p role="alert" className="assistant-error">{translate(zh,'assistant.cannotSearchReferences')}</p>}
  {current&&!current.busy&&!current.failed&&!current.indexCursor&&!current.items.length&&<p role="status" className="assistant-muted">{translate(zh,'assistant.noMatchingReferences')}</p>}
  {current&&!current.busy&&(current.nextCursor||current.indexCursor||current.failed)&&<button type="button" data-rf-variant="text" onClick={()=>void load(current.failed?undefined:current)}>{translate(zh,current.failed?'assistant.retryReferenceSearch':current.indexCursor?'assistant.continueReferenceIndex':'assistant.moreReferences')}</button>}
 </div>;
}

export function ComposerTools({locale,plugins,request,references,disabled,attachmentDisabled,canBranch,draftElement,control,onReference,onPrompt,onBranch,onCompact,onFiles}:{
 locale:AgentLocale;plugins:AgentPlugin[];request?:AssistantBridge['request'];references:AssistantReference[];disabled:boolean;attachmentDisabled:boolean;canBranch:boolean;
 draftElement:RefObject<HTMLTextAreaElement|null>;control:RefObject<ComposerControl|null>;
 onReference:(reference:AssistantReference,marker?:ComposerMarker)=>void;onPrompt:(prompt:string,marker?:ComposerMarker)=>void;
 onBranch:(marker?:ComposerMarker)=>void;onCompact:(marker?:ComposerMarker)=>void;onFiles:(files:File[])=>void;
}){
 const zh=locale==='zh';
 const filePicker=useRef<HTMLInputElement>(null),referencePicker=useRef<DialogControl>(null),commandPicker=useRef<DialogControl>(null);
 const activeMarker=useRef<ComposerMarker|undefined>(undefined);
 const commandList=useRef<HTMLDivElement>(null),commandSearch=useRef<HTMLInputElement>(null);
 const [commandQuery,setCommandQuery]=useState('');
 useImperativeHandle(control,()=>({openForMarker(marker){
  const picker=marker.symbol==='@'?referencePicker.current:commandPicker.current;
  activeMarker.current=marker;
  picker?.open();
 }}),[]);
 const commandFocus=window.matchMedia('(pointer:coarse),(width <= 600px)').matches?'[data-assistant-command-search]':'[data-assistant-command] button';
 const options={width:330,position:'anchor' as const};
 const prompts=[
  {label:translate(zh,'assistant.commandSummarize'),prompt:translate(zh,'assistant.promptSummarize')},
  {label:translate(zh,'assistant.commandToday'),prompt:translate(zh,'assistant.promptToday')},
  {label:translate(zh,'assistant.commandJournal'),prompt:translate(zh,'assistant.promptJournal')},
 ];
 const query=commandQuery.trim().replace(/^\//,'').toLocaleLowerCase();
 const selectCommand=(choose:(marker?:ComposerMarker)=>void)=>{commandPicker.current?.close();choose(activeMarker.current);};
 const rows=[
  ...prompts.map(({label,prompt})=>({label,choose:(marker?:ComposerMarker)=>onPrompt(prompt,marker)})),
  ...(canBranch?[{label:translate(zh,'assistant.commandBranch'),choose:onBranch}]:[]),
  {label:translate(zh,'assistant.contextCompactCommand',[compactCommand]),choose:onCompact},
 ].filter(({label})=>label.toLocaleLowerCase().includes(query));
 function commandKeyDown(event:KeyboardEvent){
  if(event.nativeEvent.isComposing||event.keyCode===229)return;
  if(event.target!==commandSearch.current&&!event.ctrlKey&&!event.metaKey&&!event.altKey&&/^[a-z]$/i.test(event.key)){
   event.preventDefault();
   commandSearch.current?.focus({preventScroll:true});
   setCommandQuery(event.key);
   return;
  }
  navigateChoices(event,commandList.current,commandSearch.current);
 }
 return <>
  <input ref={filePicker} type="file" accept={fileTypes} multiple hidden onChange={event=>{
   const files=Array.from(event.currentTarget.files??[]);
   event.currentTarget.value='';
   if(files.length)onFiles(files);
  }}/>
  <button type="button" data-rf-variant="ghost" data-rf-size="icon" disabled={attachmentDisabled} aria-label={translate(zh,'assistant.addAttachments')} title={translate(zh,'assistant.addAttachments')} onClick={()=>filePicker.current?.click()}><Icon name="reeflat-add" size={16}/></button>
  <DialogTrigger label={translate(zh,'assistant.addReference')} disabled={disabled||!request} control={referencePicker} anchorRef={draftElement} options={{...options,initialFocus:'[data-assistant-reference-search]'}} content={()=>request&&
   <ReferenceChoices locale={locale} plugins={plugins} request={request} references={references} onPick={reference=>{
    const marker=activeMarker.current;
    referencePicker.current?.close();
    onReference(reference,marker);
   }}/>}/>
  <DialogTrigger label={translate(zh,'assistant.quickCommands')} disabled={disabled} control={commandPicker} anchorRef={draftElement} options={{...options,initialFocus:commandFocus}} onActivate={()=>setCommandQuery('')} content={()=>
   <div className="assistant-command-picker" onKeyDown={commandKeyDown}>
    <input ref={commandSearch} data-assistant-command-search type="search" maxLength={30} aria-label={translate(zh,'assistant.searchCommands')} placeholder={translate(zh,'assistant.searchCommands')} value={commandQuery} onChange={event=>setCommandQuery(event.target.value)}/>
    <div className="assistant-picker-options" data-assistant-command ref={commandList}>
     {rows.map(({label,choose})=><button key={label} type="button" data-rf-variant="ghost" onClick={()=>selectCommand(choose)}>{label}</button>)}
    </div>
    {!rows.length&&<p role="status" className="assistant-muted">{translate(zh,'assistant.noMatchingCommands')}</p>}
   </div>}/>
 </>;
}
