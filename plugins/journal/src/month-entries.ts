import {signal} from "nsh";
import {monthEnd,monthStart} from "../../../apps/ui/date-grid";
import type {Entry,JournalClient} from "./client";
export type MonthPage={items:Entry[];cursor:string|null;revision:string;failed:boolean};
export function emptyDay(day:number,month:number,page:MonthPage|undefined,writable:boolean,pending:boolean){
 return writable&&!pending&&monthStart(day)===month&&!!page&&!page.failed&&!page.cursor&&!page.items.some(entry=>entry.day===day);
}
export function monthEntries(client:Pick<JournalClient,"entries">){
 const pages=signal(new Map<number,MonthPage>());
 let generation=0;
 function cancel(){generation++;}
 async function read(scope:readonly number[],revision:string){
  const ticket=++generation;
  function publish(month:number,page:MonthPage){
   const next=new Map(pages());
   next.delete(month);next.set(month,page);
   for(const key of next.keys()){
    if(next.size<=Math.max(8,scope.length))break;
    if(!scope.includes(key))next.delete(key);
   }
   pages.set(next);
  }
  for(const month of scope){
   if(ticket!==generation)return;
   const previous=pages().get(month);
   if(previous?.revision===revision&&(!previous.cursor||previous.failed))continue;
   const matching=previous?.revision===revision?previous:undefined;
   const items=[...matching?.items??[]];
   let cursor=matching?.cursor??null;
   try{
    do{
     const page=await client.entries({from:month,through:monthEnd(month)},cursor??undefined);
     if(ticket!==generation)return;
     items.push(...page.items);cursor=page.nextCursor;
     if(!cursor||page.items.length&&previous?.cursor!==null)publish(month,{items:[...items],cursor,revision,failed:false});
    }while(cursor);
   }catch{
    if(ticket===generation)publish(month,{items:previous?.items??items,cursor,revision,failed:true});
   }
  }
 }
 function update(entryId:string,entry?:Entry){
  cancel();
  const next=new Map(pages());
  for(const [month,page] of next){
   const belongs=entry&&monthStart(entry.day)===month,items=page.items.filter(item=>item.entryId!==entryId);
   if(belongs)items.push(entry);
   next.set(month,{...page,items});
  }
  pages.set(next);
 }
 return {pages,cancel,read,update};
}
