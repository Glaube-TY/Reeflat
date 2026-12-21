import {signal} from "nsh";
import {allocate} from "../../../apps/ui/view-resources";
import type {ViewSession} from "../../../apps/ui/view-host";
import type {MessageKey} from "../i18n/messages.mts";
import {addToMonth,emptyMonth,type Currency,type Entry,type MonthlyTotals,type Page,type Version} from "./model";

export type TextKey=MessageKey extends `accounting.${infer K}`?K:never;
export type Invoke=ViewSession["operation"];
type Outcome={outcome:"unknown"|"confirmed"|"rejected";entityId?:string;reason?:string};
const knownRejection=new Set(["conflict","invalid_argument","not_found","forbidden","read_only","statement_mismatch","statement_locked"]);
export const version=(row?:Version|null)=>({expectedRevision:row?.revision??0,...(row?{expectedVersionId:row.versionId}:{})});

export async function allPages<T>(invoke:Invoke,key:string,input:object={},active=()=>true){
 const items:T[]=[],seen=new Set<string>();
 let cursor:string|null=null;
 do{
  if(!active())throw Error("cancelled");
  const page:Page<T>=await invoke(key,{...input,...(cursor?{cursor}:{})});
  items.push(...page.items);
  cursor=page.nextCursor;
  if(cursor&&seen.has(cursor))throw Error("invalid_page");
  if(cursor)seen.add(cursor);
 }while(cursor);
 return items;
}

export function summarize(rows:Entry[],detail:boolean){
 const totals=new Map<Currency,MonthlyTotals>(),days=new Map<Currency,Map<string,MonthlyTotals>>();
 for(const entry of rows){
  const total=totals.get(entry.currency)??emptyMonth();
  addToMonth(total,detail&&entry.kind==="refund"?{kind:"income",amountMinor:entry.amountMinor,category:null}:entry);
  totals.set(entry.currency,total);
  if(detail)continue;
  const dates=days.get(entry.currency)??new Map<string,MonthlyTotals>(),daily=dates.get(entry.day)??emptyMonth();
  addToMonth(daily,entry);
  dates.set(entry.day,daily);days.set(entry.currency,dates);
 }
 return {totals,days};
}

export function ledgerWrites(invoke:Invoke,readOnly:()=>boolean,tell:(key:TextKey)=>void,changed:()=>void,nextId=allocate){
 const flying=signal(false),pending=signal("");
 const locked=()=>flying()||!!pending()||readOnly();
 const occurrences=new Map<string,string>();
 function identity(existing="",occurrence=""){
  let id=existing;
  return async()=>{
   if(!id)id=(occurrence&&occurrences.get(occurrence))||await nextId();
   if(occurrence)occurrences.set(occurrence,id);
   return id;
  };
 }
 async function recover(active:()=>boolean){
  for(const requestId of await invoke<string[]>("pending")){
   if(!active()||pending()||flying())return;
   const result=await invoke<Outcome|null>("outcome",{requestId});
   if(active()&&result?.outcome==="unknown"&&!pending()&&!flying()){pending.set(requestId);return;}
  }
 }
 async function submit(operation:string,input:object,entity?:{field:string;id:()=>Promise<string>}){
  if(locked())return false;
  flying.set(true);
  let sent="";
  try{
   const fields=entity?{...input,[entity.field]:await entity.id()}:input;
   const requestId=await nextId();
   if(readOnly())return false;
   sent=requestId;
   const result=await invoke<Outcome>(operation,{...fields,requestId});
   if(result.outcome==="rejected")throw Error(result.reason??"conflict");
   if(result.outcome!=="confirmed")throw Error("unknown");
   changed();return true;
  }catch(error){
   const code=error instanceof Error?error.message:"";
   if(!sent||knownRejection.has(code)){
    tell(code==="conflict"?"theRecordChangedYourDraftIsKept":code==="statement_locked"?"thisAffectsAReconciledDateYourInputIs":
     code==="statement_mismatch"?"theStatementAndLedgerBalancesDiffer":"saveFailedCheckTheAmountOrAccount");
    if(code==="conflict")changed();
   }else{
    pending.set(sent);tell("saveUnconfirmedYourInputIsKept");
   }
   return false;
  }finally{flying.set(false);}
 }
 async function check(){
  const requestId=pending();
  if(!requestId||flying())return;
  flying.set(true);
  try{
   const result=await invoke<Outcome>("outcome",{requestId});
   if(result.outcome!=="confirmed"&&result.outcome!=="rejected"){tell("theOriginalRequestIsStillUnconfirmed");return;}
   pending.set("");changed();
   if(result.outcome==="rejected")tell("theRequestWasRejectedYourInputIsKept");
   return result;
  }catch{tell("unableToReadTheSaveStatus");}
  finally{flying.set(false);}
 }
 return {submit,check,recover,identity,locked,hasFlight:flying,unconfirmed:()=>!!pending()};
}
export type Writes=ReturnType<typeof ledgerWrites>;
