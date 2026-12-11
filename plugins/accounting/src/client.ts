import {useCallback,useEffect,useRef,useState} from 'react';
import {newReeflatId,OperationError,type Invoke} from '@reeflat/contracts';
import {notify} from '../../../sdk/plugin/ui.js';
import type {Page} from './model';

type Outcome = {outcome:'unknown'|'confirmed'|'rejected';entityId?:string;reason?:string};
import type {Translator} from '../i18n/messages.mts';
export type Text = Translator;
const knownRejection = new Set(['conflict','invalid_argument','not_found','forbidden','read_only','statement_mismatch','statement_locked']);

export function read<T>(invoke:Invoke, key:string, input:object={}) {
 return invoke(key,input) as Promise<T>;
}

export async function allPages<T>(invoke:Invoke,key:string,input:object,signal?:AbortSignal):Promise<T[]>{
 const rows:T[]=[];
 let cursor:string|null=null;
 const seen=new Set<string>();
 do {
  signal?.throwIfAborted();
  const page:Page<T>=await read(invoke,key,{...input,...(cursor?{cursor}:{})});
  rows.push(...page.items);
  cursor=page.nextCursor;
  if(cursor&&seen.has(cursor))throw Error('invalid_page');
  if(cursor)seen.add(cursor);
 }while(cursor);
 signal?.throwIfAborted();
 return rows;
}

export function useLedgerWrites(invoke:Invoke,available:boolean,readOnly:boolean,t:Text,onChange:()=>void){
 const flying=useRef(false),pending=useRef<string|null>(null);
 const [busy,setBusy]=useState(false),[unconfirmed,setUnconfirmed]=useState(false);
 const tell=useCallback((message:string)=>notify(message,{tone:'error',duration:4500,key:'accounting-write'}),[]);
 const retain=(id:string|null)=>{pending.current=id;setUnconfirmed(!!id);};
 useEffect(()=>{
  if(!available||pending.current)return;
  let active=true;
  void read<string[]>(invoke,'pending').then(async ids=>{
   for(const id of ids){
    if(!active||pending.current||flying.current)return;
    const value=await read<Outcome|null>(invoke,'outcome',{requestId:id});
    if(active&&value?.outcome==='unknown'&&!pending.current&&!flying.current){retain(id);break;}
   }
  }).catch(()=>{});
  return()=>{active=false;};
 },[invoke,available]);
 async function submit(operation:string,input:object):Promise<boolean>{
  if(flying.current||pending.current||readOnly||!available)return false;
  const requestId=newReeflatId();
  flying.current=true;setBusy(true);
  try{
   const result=await read<Outcome>(invoke,operation,{...input,requestId});
   if(result.outcome==='rejected')throw new OperationError(result.reason??'conflict');
   if(result.outcome!=='confirmed')throw Error('unknown');
   onChange();
   return true;
  }catch(error){
   const code=error instanceof OperationError?error.code:'';
   if(knownRejection.has(code)){
    tell(code==='conflict'?t("accounting.theRecordChangedYourDraftIsKept")
     :code==='statement_locked'?t("accounting.thisAffectsAReconciledDateYourInputIs")
     :code==='statement_mismatch'?t("accounting.theStatementAndLedgerBalancesDiffer")
     :t("accounting.saveFailedCheckTheAmountOrAccount"));
    if(code==='conflict')onChange();
   }else{
    retain(requestId);
    tell(t("accounting.saveUnconfirmedYourInputIsKept"));
   }
   return false;
  }finally{flying.current=false;setBusy(false);}
 }
 async function check(){
  const requestId=pending.current;
  if(!requestId||flying.current||!available)return;
  flying.current=true;setBusy(true);
  try{
   const result=await read<Outcome>(invoke,'outcome',{requestId});
   if(result.outcome==='unknown'){
    tell(t("accounting.theOriginalRequestIsStillUnconfirmed"));
    return;
   }
   retain(null);
   onChange();
   if(result.outcome==='rejected')tell(t("accounting.theRequestWasRejectedYourInputIsKept"));
   return result;
  }catch{tell(t("accounting.unableToReadTheSaveStatus"));}
  finally{flying.current=false;setBusy(false);}
 }
 return {submit,check,busy,unconfirmed,hasFlight:()=>flying.current};
}
export type Writes = ReturnType<typeof useLedgerWrites>;
