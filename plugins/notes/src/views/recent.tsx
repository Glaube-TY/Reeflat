import {translate} from '../../i18n/messages.mts';
import {lazy,Suspense,useCallback,type ReactNode} from 'react';
import {isReeflatId} from '@reeflat/contracts';
import {SummaryList,type SummaryPage} from '../../../../packages/ui/src/summary-react';
import {isDocumentIcon,type DocumentIconValue} from '../../../../sdk/plugin/document-icon.js';
import {validTopicFolder} from '../paths';
import {noteSortMenu,noteSummaryLabels,sortOrders,useNoteListPreferences,type NoteSummaryProps,type NoteSortOrder} from '../summary-options';

const PreviewEditor=lazy(()=>import('./main'));
type RecentRow={fileId:string;title:string;icon:DocumentIconValue;updated:string;created:string};
const counts=[5,10,15,20,50] as const;
const fields=['updated','created'] as const;
export interface RecentPreferences {
 count:typeof counts[number];sortBy:typeof fields[number];sortOrder:NoteSortOrder;
}
export const defaults:RecentPreferences={count:5,sortBy:'updated',sortOrder:'desc'};
export function readPreferences(value:unknown):RecentPreferences {
 const preferences=value as RecentPreferences;
 if(!preferences||!counts.includes(preferences.count)||!fields.includes(preferences.sortBy)||
    !sortOrders.includes(preferences.sortOrder))throw Error('Invalid recent note preferences');
 return preferences;
}
export default function RecentNotes(props:NoteSummaryProps){
 return <DatedNotes {...props} {...useNoteListPreferences(props,'recent',defaults,readPreferences)}/>;
}

export type TopicFilters={folder:string;keyword:string;tag:string};
export function DatedNotes({preferences,disabled,choose,filters,controls,openFilters,...props}:NoteSummaryProps&{
 preferences?:RecentPreferences;disabled:boolean;choose?:(change:Partial<RecentPreferences>,dismiss:()=>Promise<boolean>)=>Promise<boolean>;
 filters?:TopicFilters;controls?:ReactNode;openFilters?:()=>void;
}){
 const {invoke,locale,openDetail,visible,version}=props,zh=locale==='zh',mobile=!!props.openPrimary;
 const {count:limit,sortBy,sortOrder}=preferences??defaults;
 const {folder='',keyword='',tag=''}=filters??{};
 const topic=filters!==undefined,invalidFolder=topic&&!validTopicFolder(folder),configured=!invalidFolder&&!!(folder||keyword||tag);
 const scope=topic?JSON.stringify([folder,keyword,tag]):undefined;
 const load=useCallback(async(signal:AbortSignal)=>{
  if(topic&&!configured)return [];
  const time=new Intl.DateTimeFormat(locale==='zh'?'zh-CN':'en',{month:'short',day:'numeric'});
  const seen=new Set<string>();
  async function read(signal:AbortSignal,offset:number,state?:string,shown=0):Promise<SummaryPage>{
   signal.throwIfAborted();
   const page=await invoke(topic?'topic-page':'recent-page',{
    offset,count:limit,sortBy,sortOrder,...(topic?{folder,keyword,tag}:{}),...(state===undefined?{}:{state}),
   }) as {items:RecentRow[];state:string;pending?:boolean};
   signal.throwIfAborted();
   if(!Array.isArray(page?.items)||page.items.length>5||page.items.length<shown||typeof page.state!=='string'||!page.state||page.state.length>4096||
      state!==undefined&&state!==page.state||topic&&typeof page.pending!=='boolean')throw Error('Invalid notes page');
   const items=page.items.slice(shown).map(row=>{
    if(!isReeflatId(row?.fileId)||seen.has(row.fileId)||typeof row.title!=='string'||!isDocumentIcon(row.icon)||!Number.isFinite(Date.parse(row[sortBy])))throw Error('Invalid recent note');
    seen.add(row.fileId);
    return {id:row.fileId,title:row.title,icon:row.icon,detail:time.format(new Date(row[sortBy]))};
   });
   const next=page.pending?offset:offset+5;
   return {items,next:page.pending||page.items.length===5&&next<limit?
    signal=>read(signal,next,page.state,page.pending?page.items.length:0):undefined};
  }
  let page=await read(signal,0);
  for(let step=0;mobile&&topic&&!page.items.length&&page.next&&step<3;step++)page=await page.next(signal);
  return page;
 },[invoke,limit,locale,sortBy,sortOrder,topic,configured,folder,keyword,tag,mobile]);
 const title=topic?(translate(zh, "notes.topicNotes")):(translate(zh, "notes.recentNotes"));
 const empty=translate(zh,invalidFolder?'notes.invalidTopicFolder':!topic?'notes.noNotesYet':configured?'notes.noMatchingNotes':'notes.setFiltersToShowNotes');
 return <SummaryList {...props} labels={noteSummaryLabels(props.locale)} readOnly={false} visible={visible&&!!preferences} version={version+'/'+limit+'/'+sortBy+'/'+sortOrder+'/'+(scope??'')} limit={limit}
  title={title} empty={empty} controls={controls} queryScope={scope}
  menu={choose?dismiss=>[
   ...(openFilters?[{key:'topic-filters',label:translate(zh, "notes.filters"),disabled,run:async()=>{if(await dismiss())openFilters();}}]:[]),
   {key:'recent-note-count',label:translate(zh, "notes.numberOfNotes"),children:counts.map(count=>({
    key:String(count),label:translate(zh, "notes.notes2", [count]),checked:count===limit,disabled,run:()=>choose({count},dismiss),
   }))},
   noteSortMenu(locale,fields,{sortBy,sortOrder},disabled,change=>choose(change,dismiss)),
  ]:undefined}
  load={load} onOpen={id=>openDetail('main','open-source-note',{id},true)}
  renderPreview={(item,protect,open)=><Suspense fallback={<p role="status">{translate(zh, "notes.loading2")}</p>}>
   <PreviewEditor key={item.id} {...props} compact={{id:item.id,protect,open}}/>
  </Suspense>}/>;
}
