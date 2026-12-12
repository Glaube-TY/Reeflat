import {localizedLabels, translate} from '../i18n/messages.mts';
import {useCallback,useEffect,useRef,useState} from 'react';
import {notify} from '../../../sdk/plugin/ui.js';
import type {MenuAction} from '../../../sdk/plugin/menu-react';
import type {SummaryViewProps} from '../../../packages/ui/src/summary-react';
import type {NotesProps} from './views/main';

export type NoteSummaryProps=SummaryViewProps & Pick<NotesProps,'lifecycle'|'syncPolicy'|'contentRevision'>;
const fieldLabels={
 favorited:localizedLabels("notes.favoriteTime"),
 updated:localizedLabels("notes.modifiedTime"),
 created:localizedLabels("notes.createdTime"),
};
const orderLabels={
 asc:localizedLabels("notes.ascendingOldestFirst"),
 desc:localizedLabels("notes.descendingNewestFirst"),
};
export const noteSummaryLabels=(locale:SummaryViewProps['locale'])=>({
 more:translate(locale, 'notes.summaryMoreNotes'),
 loadMoreFailed:translate(locale, 'notes.summaryLoadMoreFailed'),
 previewOpenFailed:translate(locale, 'notes.summaryOpenFailed'),
});
export const sortOrders=['asc','desc'] as const;
export type NoteSortOrder=typeof sortOrders[number];

export function noteSortMenu<Field extends keyof typeof fieldLabels>(
 locale:'zh'|'en',fields:readonly Field[],preferences:{sortBy:Field;sortOrder:NoteSortOrder},disabled:boolean,
 choose:(change:{sortBy?:Field;sortOrder?:NoteSortOrder})=>void,
):MenuAction {
 return {key:'note-sort',label:translate(locale, "notes.sortOrder"),children:[
  ...fields.map(sortBy=>({key:sortBy,label:fieldLabels[sortBy][locale],group:'field',checked:sortBy===preferences.sortBy,disabled,run:()=>choose({sortBy})})),
  ...sortOrders.map(sortOrder=>({key:sortOrder,label:orderLabels[sortOrder][locale],group:'order',checked:sortOrder===preferences.sortOrder,disabled,run:()=>choose({sortOrder})})),
 ]};
}
function matches<T extends object>(current:T,change:Partial<T>){
 return Object.entries(change).every(([key,value])=>current[key as keyof T]===value);
}

export function useNoteListPreferences<T extends object>(
 {invoke,interact,locale,available,visible,readOnly,lifecycle}:NoteSummaryProps,
 kind:'recent'|'favorite'|'topic',defaults:T,parse:(value:unknown)=>T,
){
 const [preferences,setPreferences]=useState<T>(),[saving,setSaving]=useState(false);
 const flight=useRef<Promise<boolean>|undefined>(undefined);
 const operation=kind+'-preferences';
 const read=useCallback(async()=>parse(await invoke(operation,{})),[invoke,operation,parse]);
 useEffect(()=>{
  if(!available||!visible||preferences)return;
  let current=true;
  void read().then(value=>{if(current)setPreferences(value);},()=>{if(current)setPreferences(defaults);});
  return()=>{current=false;};
 },[available,visible,preferences,read,defaults]);
 useEffect(()=>lifecycle.beforeRetire(async()=>{await flight.current;return true;}),[lifecycle]);
 function choose(change:Partial<T>,dismiss:()=>Promise<boolean>){
  if(!preferences||!available||readOnly||flight.current)return Promise.resolve(false);
  if(matches(preferences,change))return Promise.resolve(true);
  setSaving(true);
  const task=(async()=>{
   try{
    if(!await dismiss())return false;
    const saved=parse(await (interact??invoke)('set-'+operation,change));
    if(!matches(saved,change))throw Error('Note list preferences were not confirmed');
    setPreferences(saved);
    return true;
   }catch{
    const actual=await read().catch(()=>undefined);
    if(actual)setPreferences(actual);
    if(actual&&matches(actual,change))return true;
    notify(translate(locale, "notes.unableToConfirmNoteListSettings"),{tone:'error',duration:4500,key:operation});
    return false;
   }
  })();
  flight.current=task;
  return task.finally(()=>{flight.current=undefined;setSaving(false);});
 }
 return {preferences,disabled:!preferences||saving||readOnly,choose};
}
