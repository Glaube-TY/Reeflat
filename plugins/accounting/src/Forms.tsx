import {type MessageKey} from '../i18n/messages.mts';
import type {FormEvent} from 'react';
import {newReeflatId} from '@reeflat/contracts';
import {confirm} from '../../../sdk/plugin/ui.js';
import {accountKinds,currencyScale,decimal,entryKinds,localDay,toMinor,type Account,type AccountKind,type Currency,type Entry,type EntryKind} from './model';
import type {Text,Writes} from './client';

export const kindLabels:Record<EntryKind,MessageKey>={expense:"accounting.expense",income:"accounting.income",transfer:"accounting.transfer",adjustment:"accounting.adjustment",refund:"accounting.refund"};
export const accountLabels:Record<AccountKind,MessageKey>={cash:"accounting.cash",bank:"accounting.bankAccount",credit:"accounting.creditCard",other:"accounting.other"};
export const categories=["accounting.category.food", "accounting.category.shopping", "accounting.category.transport", "accounting.category.housing", "accounting.category.health", "accounting.category.leisure", "accounting.category.salary","accounting.other"] as const;
const accountLabel=(account:Account)=>account.name+' · '+account.currency;

export type EntryDraft={
 record:Entry|null; id:string; dirty:boolean; failed:boolean; day:string; kind:EntryKind; amount:string;
 accountId:string; targetId:string; category:string; memo:string; tags:string;
 refundOf?:string; refundCategories?:string[]; parts:{category:string;amount:string}[];
};
export function entryDraft(record:Entry|null=null,accountId=''):EntryDraft{
 return {record,id:record?.entryId??newReeflatId(),dirty:false,failed:false,day:record?.day??localDay(),kind:record?.kind??'expense',
  amount:record?decimal(record.amountMinor,record.currency):'',accountId:record?.accountId??accountId,targetId:record?.targetId??'',
  category:record?.category??'',memo:record?.memo??'',tags:record?.tags??'',refundOf:record?.refundOf,
  parts:record?.parts?.map(part=>({category:part.category,amount:decimal(part.amountMinor,record.currency)}))??[]};
}

export function EntryForm({draft,change,accounts,t,locale,locked,writes,closed,discard,check,refund}:{
 draft:EntryDraft; change:(patch:Partial<EntryDraft>)=>void; accounts:Account[]; t:Text; locale:'zh'|'en'; locked:boolean;
 writes:Writes;closed:(accountId:string)=>void;discard:()=>void;check:()=>Promise<void>;
 refund:(entry:Entry)=>void;
}){
 const account=accounts.find(a=>a.accountId===draft.accountId)??(!draft.accountId?accounts[0]:undefined);
 const targets=accounts.filter(a=>a.accountId!==account?.accountId&&a.currency===account?.currency);
 const categorized=draft.kind==='expense'||draft.kind==='income'||draft.kind==='refund';
 const split=categorized&&draft.parts.length>0;
 const amount=account?toMinor(draft.amount,account.currency):null;
 const parts=split&&account?draft.parts.map(row=>({category:row.category.trim(),amountMinor:toMinor(row.amount,account.currency)??0})):[];
 const remaining=(amount??0)-parts.reduce((sum,row)=>sum+row.amountMinor,0);
 const validCategories=split?remaining===0&&parts.every(row=>row.category&&row.amountMinor>0)&&new Set(parts.map(row=>row.category)).size===parts.length:
  !!draft.category.trim();
 const valid=!!amount&&(amount>0||draft.kind==='adjustment')&&!!account&&!!draft.day&&
  (draft.kind!=='transfer'||targets.some(a=>a.accountId===draft.targetId))&&(!categorized||validCategories);
 const update=(patch:Partial<EntryDraft>)=>change({...patch,dirty:true,failed:false});
 const categoryOptions=draft.refundCategories??categories.map(key=>t(key));
 const listId='entry-categories-'+draft.id;
 const editPart=(index:number,patch:Partial<EntryDraft['parts'][number]>)=>update({parts:draft.parts.map((part,i)=>i===index?{...part,...patch}:part)});
 async function save(event:FormEvent){
  event.preventDefault();
  if(!valid||locked||!account||amount===null)return;
  const result=await writes.submit('save-entry',{
   entryId:draft.id,expectedRevision:draft.record?.revision??0,
   ...(draft.record?{expectedVersionId:draft.record.versionId}:{}),day:draft.day,kind:draft.kind,amountMinor:amount,
   accountId:account.accountId,...(draft.kind==='transfer'?{targetId:draft.targetId}:{}),
   ...(split?{parts}:categorized?{category:draft.category.trim()}:{}),
   ...(draft.memo.trim()?{memo:draft.memo.trim()}:{}),...(draft.tags.trim()?{tags:draft.tags.trim()}:{}),
   ...(draft.refundOf?{refundOf:draft.refundOf}:{}),
  });
  if(result)closed(account.accountId);else change({failed:true});
 }
 async function remove(){
  if(!draft.record||locked||!await confirm({message:t("accounting.deleteThisEntryAndUpdateTheAccountBalances"),tone:'danger'}))return;
  const result=await writes.submit('remove-entry',{entryId:draft.id,expectedRevision:draft.record.revision,expectedVersionId:draft.record.versionId});
  if(result)closed(draft.record.accountId);else change({failed:true});
 }
 return <form className="accounting-form" onSubmit={save} aria-label={t("accounting.entryForm")}>
  <h2>{draft.kind==='refund'?t("accounting.linkedRefund"):draft.record?t("accounting.editEntry"):t("accounting.recordEntry")}</h2>
  <fieldset disabled={writes.busy||writes.unconfirmed}>
  <label className="accounting-amount"><span>{t("accounting.amount")}{account?' · '+account.currency:''}</span>
   <input data-accounting-amount type="text" inputMode={draft.kind==='adjustment'?'text':'decimal'} value={draft.amount} maxLength={26} placeholder={account?.currency==='JPY'||account?.currency==='KRW'?'0':'0.00'}
    onChange={event=>update({amount:event.target.value})} autoComplete="off"/>
  </label>
  {draft.kind!=='refund'&&<div className="accounting-kinds" role="group" aria-label={t("accounting.entryType")}>
   {entryKinds.map(kind=><button key={kind} type="button" data-rf-variant="ghost" aria-pressed={draft.kind===kind}
    onClick={()=>update({kind})}>{t(kindLabels[kind])}</button>)}
  </div>}
  <div className="accounting-fields">
   <label>{draft.kind==='transfer'?t("accounting.fromAccount"):t("accounting.account")}
    <select value={account?.accountId??''} disabled={draft.kind==='refund'} onChange={event=>update({accountId:event.target.value,targetId:''})}>
     {!account&&<option value="">{t("accounting.chooseAnAccount")}</option>}
     {accounts.map(a=><option key={a.accountId} value={a.accountId}>{accountLabel(a)}</option>)}
    </select>
   </label>
   {draft.kind==='transfer'&&<label>{t("accounting.toAccount")}
    <select value={draft.targetId} onChange={event=>update({targetId:event.target.value})}>
     <option value="">{t("accounting.chooseASameCurrencyAccount")}</option>
     {targets.map(a=><option key={a.accountId} value={a.accountId}>{accountLabel(a)}</option>)}
    </select></label>}
   {!accounts.length&&<p role="status">{t("accounting.addAnAccountInAccountsYourAmountIs")}</p>}
   {categorized&&<>
    <datalist id={listId}>{categoryOptions.map(name=><option key={name} value={name}/>)}</datalist>
    {!split&&<label>{t("accounting.category")}
     <input list={listId} value={draft.category} maxLength={64} onChange={event=>update({category:event.target.value})}/>
    </label>}
    {split?<div className="accounting-splits" aria-label={t("accounting.splitDetails")}>
     {draft.parts.map((part,index)=><div className="accounting-inline" key={index}>
      <input aria-label={t("accounting.splitCategory")+' '+(index+1)} list={listId} value={part.category} maxLength={64} onChange={event=>editPart(index,{category:event.target.value})}/>
      <input aria-label={t("accounting.splitAmount")+' '+(index+1)} inputMode="decimal" value={part.amount} maxLength={26} onChange={event=>editPart(index,{amount:event.target.value})}/>
      {draft.parts.length>2&&<button type="button" data-rf-variant="text" aria-label={t("accounting.removeSplit")+' '+(index+1)}
       onClick={()=>update({parts:draft.parts.filter((_,i)=>i!==index)})}>×</button>}
     </div>)}
     <div className="accounting-inline">
      {draft.parts.length<16&&<button type="button" data-rf-variant="text" onClick={()=>update({parts:[...draft.parts,{category:'',amount:''}]})}>{t("accounting.addCategory")}</button>}
      <button type="button" data-rf-variant="text" onClick={()=>update({parts:[],category:draft.parts[0]?.category??''})}>{t("accounting.useOneCategory")}</button>
      {account&&remaining!==0&&<small role="status">{t("accounting.unallocated")} {decimal(remaining,account.currency)}</small>}
     </div>
    </div>:<button type="button" data-rf-variant="text" className="accounting-start"
      onClick={()=>update({parts:[{category:draft.category,amount:''},{category:'',amount:''}]})}>{t("accounting.splitCategories")}</button>}
   </>}
   <label>{t("accounting.date")}<input type="date" value={draft.day} onChange={event=>update({day:event.target.value})}/></label>
   <details><summary>{t("accounting.memo")}{draft.tags&&' · '+t("accounting.tags")}</summary>
    <input aria-label={t("accounting.memo")} value={draft.memo} maxLength={240} onChange={event=>update({memo:event.target.value})}/>
    <label>{t("accounting.tags")}<input value={draft.tags} maxLength={160} onChange={event=>update({tags:event.target.value})}/></label>
   </details>
  </div>
  </fieldset>
  <footer>
   {writes.unconfirmed&&<button type="button" data-rf-variant="text" disabled={writes.busy} onClick={()=>void check()}>{t("accounting.checkSave")}</button>}
   {draft.failed&&<small role="status">{writes.unconfirmed?t("accounting.saveUnconfirmed"):t("accounting.unsaved")}</small>}
   {draft.dirty&&!writes.unconfirmed&&<button type="button" data-rf-variant="text" disabled={writes.busy} onClick={discard}>{t("accounting.discardDraft")}</button>}
   {draft.record?.kind==='expense'&&!draft.dirty&&<button type="button" data-rf-variant="text" disabled={locked}
    onClick={()=>refund(draft.record!)}>{t("accounting.recordRefund")}</button>}
   {draft.record&&<button type="button" data-rf-variant="text" disabled={locked} onClick={()=>void remove()}>{t("accounting.deleteEntry")}</button>}
   <button type="submit" data-rf-variant="primary" disabled={locked||!valid}>{t("accounting.saveEntry")}</button>
  </footer>
 </form>;
}

export type AccountDraft={record:Account|null;id:string;dirty:boolean;failed:boolean;name:string;kind:AccountKind;currency:Currency;opening:string;archived:boolean};
export function accountDraft(record:Account|null=null):AccountDraft{
 return {record,id:record?.accountId??newReeflatId(),dirty:false,failed:false,name:record?.name??'',kind:record?.kind??'bank',
  currency:record?.currency??'CNY',opening:record?decimal(record.openingMinor,record.currency):'0',archived:record?.archived??false};
}

export function AccountForm({draft,change,t,locked,writes,closed,discard,check}:{
 draft:AccountDraft;change:(patch:Partial<AccountDraft>)=>void;t:Text;locked:boolean;writes:Writes;closed:()=>void;discard:()=>void;check:()=>Promise<void>;
}){
 const openingMinor=toMinor(draft.opening,draft.currency);
 const update=(patch:Partial<AccountDraft>)=>change({...patch,dirty:true,failed:false});
 const canArchive=!!draft.record&&(draft.record.openingMinor+draft.record.postedMinor===0);
 async function save(event:FormEvent){
  event.preventDefault();
  if(locked||openingMinor===null||!draft.name.trim())return;
  const result=await writes.submit('save-account',{accountId:draft.id,expectedRevision:draft.record?.revision??0,
    ...(draft.record?{expectedVersionId:draft.record.versionId}:{}),name:draft.name.trim(),
    kind:draft.kind,currency:draft.currency,openingMinor,archived:draft.archived});
  if(result)closed();else change({failed:true});
 }
 return <form className="accounting-form" onSubmit={save} aria-label={t("accounting.accountForm")}>
  <h2>{draft.record?t("accounting.editAccount"):t("accounting.addAccount")}</h2>
  <fieldset disabled={writes.busy||writes.unconfirmed}>
  <label>{t("accounting.accountName")}<input value={draft.name} maxLength={80} onChange={event=>update({name:event.target.value})}/></label>
  <label>{t("accounting.accountType")}<select value={draft.kind} onChange={event=>update({kind:event.target.value as AccountKind})}>
   {accountKinds.map(kind=><option key={kind} value={kind}>{t(accountLabels[kind])}</option>)}
  </select></label>
  <label>{t("accounting.currency")}<select value={draft.currency} disabled={!!draft.record} onChange={event=>update({currency:event.target.value as Currency})}>
   {Object.keys(currencyScale).map(code=><option key={code}>{code}</option>)}
  </select></label>
  <label>{t("accounting.openingBalance")}<input value={draft.opening} readOnly={!!draft.record} inputMode="text" maxLength={26}
   onChange={event=>update({opening:event.target.value})}/></label>
  {canArchive&&<label data-rf-ui="check-label"><input type="checkbox" checked={draft.archived} onChange={event=>update({archived:event.target.checked})}/>{t("accounting.archiveAccount")}</label>}
  </fieldset>
  <footer>
   {writes.unconfirmed&&<button type="button" data-rf-variant="text" disabled={writes.busy} onClick={()=>void check()}>{t("accounting.checkSave")}</button>}
   {draft.failed&&<small role="status">{writes.unconfirmed?t("accounting.saveUnconfirmed"):t("accounting.unsaved")}</small>}
   {draft.dirty&&!writes.unconfirmed&&<button type="button" data-rf-variant="text" disabled={writes.busy} onClick={discard}>{t("accounting.discardDraft")}</button>}
   <button type="submit" data-rf-variant="primary" disabled={locked||openingMinor===null||!draft.name.trim()}>{t("accounting.saveAccount")}</button>
  </footer>
 </form>;
}
