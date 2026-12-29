import {signal} from "nsh";
import {monthStart,moveMonth} from "../../../apps/ui/date-grid";
import type {DayCounts,Entry,JournalClient,Mood} from "./client";
export type MonthPage={items:Entry[];groups:DayCounts[];revision:string;failed:boolean};
export function emptyDay(day:number,month:number,page:MonthPage|undefined,writable:boolean,pending:boolean){
 return writable&&!pending&&monthStart(day)===month&&!!page&&!page.failed&&!page.groups.some(([date])=>date===day);
}
export function monthEntries(client:Pick<JournalClient,"monthDays">){
 const page=signal<MonthPage>();
 let controller:AbortController|undefined;
 function cancel(){controller?.abort();}
 async function read(month:number,revision:string,mood:Mood|null){
  cancel();
  const active=new AbortController();
  controller=active;
  try{
   const summary=await client.monthDays(month,moveMonth(month,1)??100000101,mood,active.signal);
   if(!active.signal.aborted)page.set({...summary,revision,failed:false});
  }catch{
   if(!active.signal.aborted)page.set({items:[],groups:[],revision,failed:true});
  }
 }
 return {page,cancel,read};
}
