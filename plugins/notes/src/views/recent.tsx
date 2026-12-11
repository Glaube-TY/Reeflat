import {translate} from '../../i18n/messages.mts';
import {lazy,Suspense,useCallback,type ReactNode} from 'react';
import {OperationError,isReeflatId} from '@reeflat/contracts';
import {SummaryList,type SummaryItem} from '../../../../packages/ui/src/summary-react';
import {isDocumentIcon,type DocumentIconValue} from '../../../../sdk/plugin/document-icon.js';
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
 preferences?:RecentPreferences;disabled:boolean;choose:(change:Partial<RecentPreferences>,dismiss:()=>Promise<boolean>)=>Promise<boolean>;
 filters?:TopicFilters;controls?:ReactNode;openFilters?:()=>void;
}){
 const {invoke,locale,openDetail,visible,version}=props,zh=locale==='zh';
 const {count:limit,sortBy,sortOrder}=preferences??defaults;
 const {folder='',keyword='',tag=''}=filters??{};
 const topic=filters!==undefined,configured=!!(folder||keyword||tag);
 const scope=topic?JSON.stringify([folder,keyword,tag]):undefined;
 const load=useCallback(async(publish:(items:SummaryItem[])=>void,signal:AbortSignal)=>{
  if(topic&&!configured)return [];
  const time=new Intl.DateTimeFormat(locale==='zh'?'zh-CN':'en',{month:'short',day:'numeric'});
  for(let attempt=0;;attempt++){
   const items:SummaryItem[]=[],seen=new Set<string>();
   let state:string|undefined;
   try{
    for(let offset=0;offset<limit;offset+=5){
     signal.throwIfAborted();
     const order={offset,count:limit,sortBy,sortOrder};
     let page;
     do{
      signal.throwIfAborted();
      page=await invoke(topic?'topic-page':'recent-page',{
       ...order,...(topic?{folder,keyword,tag}:{}),...(state===undefined?{}:{state}),
      }) as {items:RecentRow[];state:string;pending?:boolean};
      signal.throwIfAborted();
      if(!Array.isArray(page?.items)||page.items.length>5||typeof page.state!=='string'||!page.state||page.state.length>4096||
         state!==undefined&&state!==page.state||topic&&typeof page.pending!=='boolean')throw Error('Invalid notes page');
      state=page.state;
     }while(page.pending);
     for(const row of page.items){
      if(!isReeflatId(row?.fileId)||seen.has(row.fileId)||typeof row.title!=='string'||!isDocumentIcon(row.icon)||!Number.isFinite(Date.parse(row[sortBy])))throw Error('Invalid recent note');
      seen.add(row.fileId);
      items.push({id:row.fileId,title:row.title,icon:row.icon,detail:time.format(new Date(row[sortBy]))});
     }
     if(page.items.length<5||items.length===limit)return items;
     publish(items.slice());
    }
    return items;
   }catch(error){
    if(signal.aborted||attempt>0||!(error instanceof OperationError)||error.code!=='conflict')throw error;
   }
  }
 },[invoke,limit,locale,sortBy,sortOrder,topic,configured,folder,keyword,tag]);
 const title=topic?(translate(zh, "notes.topicNotes")):(translate(zh, "notes.recentNotes"));
 const empty=topic?(configured?(translate(zh, "notes.noMatchingNotes")):(translate(zh, "notes.setFiltersToShowNotes"))):(translate(zh, "notes.noNotesYet"));
 return <SummaryList {...props} labels={noteSummaryLabels(props.locale)} readOnly={false} visible={visible&&!!preferences} version={version+'/'+limit+'/'+sortBy+'/'+sortOrder+'/'+(scope??'')} limit={limit}
  title={title} empty={empty} controls={controls} queryScope={scope}
  menu={dismiss=>[
   ...(openFilters?[{key:'topic-filters',label:translate(zh, "notes.filters"),disabled,run:async()=>{if(await dismiss())openFilters();}}]:[]),
   {key:'recent-note-count',label:translate(zh, "notes.numberOfNotes"),children:counts.map(count=>({
    key:String(count),label:translate(zh, "notes.notes2", [count]),checked:count===limit,disabled,run:()=>choose({count},dismiss),
   }))},
   noteSortMenu(locale,fields,{sortBy,sortOrder},disabled,change=>choose(change,dismiss)),
  ]}
  load={load} onOpen={id=>openDetail('main','open-source-note',{id},true)}
  renderPreview={(item,protect,open)=><Suspense fallback={<p role="status">{translate(zh, "notes.loading2")}</p>}>
   <PreviewEditor key={item.id} {...props} compact={{id:item.id,protect,open}}/>
  </Suspense>}/>;
}
