import {localizedLabels, translate} from '../i18n/messages.mts';
type MenuAction={key:string;label:string;children?:Array<MenuAction & {group:string;checked:boolean;disabled:boolean;run:()=>void}>};
const fieldLabels={
 favorited:localizedLabels("notes.favoriteTime"),
 updated:localizedLabels("notes.modifiedTime"),
 created:localizedLabels("notes.createdTime"),
};
const orderLabels={
 asc:localizedLabels("notes.ascendingOldestFirst"),
 desc:localizedLabels("notes.descendingNewestFirst"),
};
export const noteSummaryLabels=(locale:'zh'|'en')=>({
 more:translate(locale, 'notes.summaryMoreNotes'),
 loadMoreFailed:translate(locale, 'notes.summaryLoadMoreFailed'),
 previewOpenFailed:translate(locale, 'notes.summaryOpenFailed'),
});
export function noteListPreferences<T extends object>(kind:'recent'|'favorite'|'topic',parse:(value:unknown)=>T,
 operation:(key:string,input:object,interaction:boolean)=>Promise<unknown>,changed:(value:T)=>void){
 const key=kind+'-preferences';
 let flight:Promise<boolean>|undefined;
 const read=async()=>parse(await operation(key,{},false));
 function choose(current:T,patch:Partial<T>,readOnly:boolean,dismiss:()=>Promise<boolean>){
  if(readOnly||flight)return Promise.resolve(false);
  const matches=(row:T)=>Object.keys(patch).every(field=>row[field as keyof T]===patch[field as keyof T]);
  if(matches(current))return Promise.resolve(true);
  flight=(async()=>{
   if(!await dismiss())return false;
   try{
    const saved=parse(await operation('set-'+key,patch,true));
    if(matches(saved)){changed(saved);return true;}
   }catch{}
   const actual=await read();
   changed(actual);return matches(actual);
  })().finally(()=>{flight=undefined;});
  return flight;
 }
 return {read,choose,canLeave:()=>!flight,async leave(){await flight;return true;}};
}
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
