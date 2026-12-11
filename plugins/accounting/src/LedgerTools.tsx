import {useEffect,useRef,useState,type FormEvent} from 'react';
import {newReeflatId,type Invoke} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../sdk/plugin/dialog-react';
import {confirm,notify} from '../../../sdk/plugin/ui.js';
import {allPages,read,type Text,type Writes} from './client';
import {kindLabels} from './Forms';
import {currencyScale,decimal,localDay,toMinor,validDay,type Account,type Budget,type Currency,type DueBill,type MonthlyTotals,type Schedule,type Version} from './model';

const version=(record:Version|null)=>({expectedRevision:record?.revision??0,...(record?{expectedVersionId:record.versionId}:{})});

export function Reconciliation({invoke,account,t,locked,position,writes,closeAccount}:{
 invoke:Invoke;account:Account;t:Text;locked:boolean;position:'bottom'|'center';writes:Writes;closeAccount:()=>void;
}){
 const control=useRef<DialogControl>(null);
 return <DialogTrigger control={control} label={t("accounting.reconcileStatement")} variant="text" disabled={locked}
  options={{position,beforeClose:()=>!writes.hasFlight()}} content={()=> <StatementForm account={account} invoke={invoke}
   t={t} writes={writes} closed={()=>{control.current?.close();closeAccount();}}/>}>
  {t("accounting.reconcileStatement")}
 </DialogTrigger>;
}

function StatementForm({account,invoke,t,writes,closed}:{account:Account;invoke:Invoke;t:Text;writes:Writes;closed:()=>void}){
 const [day,setDay]=useState(account.statement?.day??localDay()),[amount,setAmount]=useState(account.statement?decimal(account.statement.amountMinor,account.currency):'');
 const [ledger,setLedger]=useState<{day:string;minor:bigint}>();
 const [error,setError]=useState(false);
 useEffect(()=>{
  if(!validDay(day))return;
  let active=true;
  setError(false);
  void read<{balanceMinor:string}>(invoke,'statement-balance',{accountId:account.accountId,day}).then(reply=>{
   if(active)setLedger({day,minor:BigInt(reply.balanceMinor)});
  }).catch(()=>{if(active)setError(true);});
  return()=>{active=false;};
 },[invoke,day,account.accountId,writes.busy]);
 const statement=toMinor(amount,account.currency),ready=ledger?.day===day&&!error;
 const difference=ready&&statement!==null?ledger.minor-BigInt(statement):null;
 async function submit(event:FormEvent){
  event.preventDefault();
  if(difference!==0n||statement===null)return;
  if(await writes.submit('reconcile',{accountId:account.accountId,...version(account),day,amountMinor:statement}))closed();
 }
 async function undo(){
  if(!await confirm({message:t("accounting.undoTheReconciliationToEditEntriesInThis")}))return;
  if(await writes.submit('reconcile',{accountId:account.accountId,...version(account),undo:true}))closed();
 }
 return <form className="accounting-form" onSubmit={submit} aria-label={t("accounting.reconcileStatement")}>
  <h2>{t("accounting.reconcileStatement")}</h2>
  <label>{t("accounting.statementEndDate")}<input type="date" value={day} min={account.statement?.day} max={localDay()} onChange={e=>setDay(e.target.value)}/></label>
  <label>{t("accounting.statementBalance")} · {account.currency}<input inputMode="text" value={amount} onChange={e=>setAmount(e.target.value)} maxLength={26}/></label>
  {ready&&<dl className="accounting-totals">
   <div><dt>{t("accounting.ledgerBalance")}</dt><dd>{decimal(ledger.minor,account.currency)}</dd></div>
   {difference!==null&&<div><dt>{t("accounting.difference")}</dt><dd data-ledger-difference>{decimal(difference,account.currency)}</dd></div>}
  </dl>}
  {error&&<p role="status">{t("accounting.unableToCalculateTheBalance")}</p>}
  <footer>
   {account.statement&&<button type="button" data-rf-variant="text" disabled={writes.busy||writes.unconfirmed} onClick={()=>void undo()}>{t("accounting.undoReconciliation")}</button>}
   <button type="submit" data-rf-variant="primary" disabled={difference!==0n||day>localDay()||writes.busy||writes.unconfirmed}>{t("accounting.reconcile")}</button>
  </footer>
 </form>;
}

export function Bills({invoke,accounts,t,writes,revision,available,locked,position}:{
 invoke:Invoke;accounts:Account[];t:Text;writes:Writes;revision:number;available:boolean;locked:boolean;position:'bottom'|'center';
}){
 const [rows,setRows]=useState<DueBill[]>([]),[error,setError]=useState(false),[retry,setRetry]=useState(0);
 const [target,setTarget]=useState<DueBill|null>(null),control=useRef<DialogControl>(null),desired=useRef<DueBill|null>(null);
 const names=new Map(accounts.map(row=>[row.accountId,row.name])),today=localDay();
 useEffect(()=>{
  if(!available)return;
  const controller=new AbortController();
  void allPages<DueBill>(invoke,'schedules',{},controller.signal).then(value=>{setRows(value);setError(false);})
   .catch(()=>{if(!controller.signal.aborted)setError(true);});
  return()=>controller.abort();
 },[invoke,revision,available,retry]);
 function select(bill:DueBill){
  desired.current=bill;
  control.current?.open();
 }
 async function record(bill:DueBill){
  if(!bill.nextDay||!await confirm({
   message:bill.name+' · '+bill.nextDay+' · '+decimal(bill.amountMinor,bill.currency)+' '+bill.currency,
   confirmLabel:t("accounting.postBill"),
  }))return;
  await writes.submit('post-schedule',{scheduleId:bill.scheduleId,entryId:newReeflatId(),...version(bill),day:bill.nextDay,postingDay:today});
 }
 return <section className="accounting-bills" aria-label={t("accounting.recurringBills")}>
  <DialogTrigger label={t("accounting.addRecurringBill")} variant="text" control={control} disabled={locked}
   onActivate={()=>{setTarget(desired.current);desired.current=null;}} options={{position,beforeClose:()=>!writes.hasFlight()}}
   content={()=> <BillForm key={target?.scheduleId??'new'} row={target} accounts={accounts} t={t} writes={writes} close={()=>control.current?.close()}/>}>
   {t("accounting.addRecurringBill")}
  </DialogTrigger>
  <ul className="accounting-list">
   {rows.map(bill=><li key={bill.scheduleId} className="accounting-bill">
    <button type="button" data-rf-variant="ghost" onClick={()=>select(bill)}>
     <span className="accounting-row-main"><strong>{bill.name}</strong>
      <small>{names.get(bill.accountId)??bill.currency} · {bill.active?(bill.nextDay??t("accounting.noLaterDate")):t("accounting.paused")}</small>
     </span>
     <strong>{decimal(bill.amountMinor,bill.currency)} {bill.currency}</strong>
    </button>
    {bill.nextDay&&bill.nextDay<=today&&<button type="button" data-rf-variant="text" className="accounting-post"
     disabled={locked} onClick={()=>void record(bill)}>{t("accounting.post")}</button>}
   </li>)}
  </ul>
  {error?<button type="button" data-rf-variant="text" onClick={()=>setRetry(value=>value+1)}>{t("accounting.reloadBills")}</button>:
   !rows.length&&<p className="accounting-empty">{t("accounting.noRecurringBills")}</p>}
 </section>;
}

function BillForm({row,accounts,t,writes,close}:{row:DueBill|null;accounts:Account[];t:Text;writes:Writes;close:()=>void}){
 const [name,setName]=useState(row?.name??''),[day,setDay]=useState(row?.day??localDay());
 const [frequency,setFrequency]=useState<Schedule['frequency']>(row?.frequency??'monthly');
 const [active,setActive]=useState(row?.active??true),[kind,setKind]=useState<Schedule['kind']>(row?.kind??'expense');
 const [accountId,setAccount]=useState(row?.accountId??accounts[0]?.accountId??''),[targetId,setTarget]=useState(row?.targetId??'');
 const [amount,setAmount]=useState(row?decimal(row.amountMinor,row.currency):''),[category,setCategory]=useState(row?.category??'');
 const account=accounts.find(a=>a.accountId===accountId);
 const targets=accounts.filter(a=>!a.archived&&a.accountId!==accountId&&a.currency===account?.currency);
 const minor=account?toMinor(amount,account.currency):null;
 const canSave=name.trim()&&validDay(day)&&minor!==null&&minor>0&&account&&(!active||!account.archived)&&
  (kind==='transfer'?targets.some(row=>row.accountId===targetId)||!active&&targetId:category.trim());
 async function save(event:FormEvent){
  event.preventDefault();
  if(!canSave)return;
  if(await writes.submit('save-schedule',{scheduleId:row?.scheduleId??newReeflatId(),...version(row),name:name.trim(),day,
   frequency,active,kind,amountMinor:minor,accountId,...(kind==='transfer'?{targetId}:{category:category.trim()})}))close();
 }
 async function remove(){
  if(row&&!row.hasHistory&&await confirm({message:t("accounting.removeThisRecurringBill"),tone:'danger'})&&
   await writes.submit('save-schedule',{scheduleId:row.scheduleId,...version(row),remove:true}))close();
 }
 return <form className="accounting-form" onSubmit={save} aria-label={t("accounting.recurringBillForm")}>
  <h2>{row?t("accounting.editRecurringBill"):t("accounting.addRecurringBill")}</h2>
  <label>{t("accounting.billName")}<input value={name} onChange={e=>setName(e.target.value)} maxLength={80}/></label>
  <label>{t("accounting.amount")}{account?' · '+account.currency:''}<input value={amount} onChange={e=>setAmount(e.target.value)} inputMode="decimal" maxLength={26}/></label>
  <div className="accounting-pair">
   <label>{t("accounting.frequency")}<select value={frequency} disabled={row?.hasHistory} onChange={e=>setFrequency(e.target.value as Schedule['frequency'])}>
    <option value="weekly">{t("accounting.weekly")}</option><option value="monthly">{t("accounting.monthly")}</option><option value="yearly">{t("accounting.yearly")}</option>
   </select></label>
   <label>{t("accounting.firstDate")}<input type="date" value={day} disabled={row?.hasHistory} onChange={e=>setDay(e.target.value)}/></label>
  </div>
  <label>{t("accounting.entryType")}<select value={kind} onChange={e=>setKind(e.target.value as Schedule['kind'])}>
   {(['expense','income','transfer'] as const).map(key=><option value={key} key={key}>{t(kindLabels[key])}</option>)}
  </select></label>
  <label>{t("accounting.account")}<select value={accountId} onChange={e=>{setAccount(e.target.value);setTarget('');}}>
   <option value="">{t("accounting.chooseAnAccount")}</option>
   {accounts.filter(a=>!a.archived||a.accountId===row?.accountId).map(a=><option key={a.accountId} value={a.accountId}>{a.name} · {a.currency}</option>)}
  </select></label>
  {kind==='transfer'?<label>{t("accounting.toAccount")}<select value={targetId} onChange={e=>setTarget(e.target.value)}>
   <option value="">{t("accounting.chooseAnAccount")}</option>
   {targets.map(a=><option key={a.accountId} value={a.accountId}>{a.name} · {a.currency}</option>)}
  </select></label>:<label>{t("accounting.category")}<input value={category} onChange={e=>setCategory(e.target.value)} maxLength={64}/></label>}
  {row&&<label data-rf-ui="check-label"><input type="checkbox" checked={active} onChange={e=>setActive(e.target.checked)}/>{t("accounting.active2")}</label>}
  <footer>
   {row&&!row.hasHistory&&<button type="button" data-rf-variant="text" disabled={writes.busy||writes.unconfirmed} onClick={()=>void remove()}>{t("accounting.removeBill")}</button>}
   <button type="submit" data-rf-variant="primary" disabled={!canSave||writes.busy||writes.unconfirmed}>{t("accounting.saveBill")}</button>
  </footer>
 </form>;
}

export function BudgetList({rows,month,totals,t,writes,locked,position}:{
 rows:Budget[];month:string;totals:Map<Currency,MonthlyTotals>;t:Text;writes:Writes;locked:boolean;position:'bottom'|'center';
}){
 const [target,setTarget]=useState<Budget|null>(null),control=useRef<DialogControl>(null),desired=useRef<Budget|null>(null);
 return <section className="accounting-budget" aria-label={t("accounting.monthlyBudget")}>
  <DialogTrigger label={t("accounting.setBudget")} variant="text" control={control} disabled={locked} onActivate={()=>{setTarget(desired.current);desired.current=null;}}
   options={{position,beforeClose:()=>!writes.hasFlight()}} content={()=> <BudgetForm key={target?.budgetId??'new'} row={target} month={month}
    t={t} writes={writes} close={()=>control.current?.close()}/>}>
   {t("accounting.setBudget")}
  </DialogTrigger>
  <ul className="accounting-list">
   {rows.map(row=>{
    const summary=totals.get(row.currency);
    const spent=row.category?summary?.categories.get(row.category)??0n:summary?.expense??0n;
    const remaining=BigInt(row.amountMinor)-spent;
    return <li key={row.budgetId}>
     <button type="button" data-rf-variant="ghost" onClick={()=>{desired.current=row;control.current?.open();}}>
      <span className="accounting-row-main"><strong>{row.category??t("accounting.totalMonthlyBudget")} · {row.currency}</strong>
       <small>{t("accounting.used")} {decimal(spent,row.currency)} / {decimal(row.amountMinor,row.currency)}</small>
      </span>
      <strong data-budget-remaining>{remaining<0n?t("accounting.over"):t("accounting.left")} {decimal(remaining<0n?-remaining:remaining,row.currency)}</strong>
     </button>
    </li>;
   })}
  </ul>
 </section>;
}

function BudgetForm({row,month,t,writes,close}:{row:Budget|null;month:string;t:Text;writes:Writes;close:()=>void}){
 const [currency,setCurrency]=useState<Currency>(row?.currency??'CNY'),[category,setCategory]=useState(row?.category??'');
 const [amount,setAmount]=useState(row?decimal(row.amountMinor,row.currency):'');
 const minor=toMinor(amount,currency);
 async function save(event:FormEvent){
  event.preventDefault();
  if(!minor||minor<0)return;
  if(await writes.submit('save-budget',{budgetId:row?.budgetId??newReeflatId(),...version(row),month,currency,
   amountMinor:minor,...(category.trim()?{category:category.trim()}:{})}))close();
 }
 async function remove(){
  if(row&&await confirm({message:t("accounting.removeThisBudget"),tone:'danger'})&&
   await writes.submit('save-budget',{budgetId:row.budgetId,...version(row),remove:true}))close();
 }
 return <form className="accounting-form" onSubmit={save} aria-label={t("accounting.budgetForm")}>
  <h2>{t("accounting.monthlyBudget")} · {month}</h2>
  <label>{t("accounting.currency")}<select value={currency} onChange={e=>setCurrency(e.target.value as Currency)}>
   {Object.keys(currencyScale).map(code=><option key={code}>{code}</option>)}
  </select></label>
  <label>{t("accounting.category")}<input value={category} onChange={e=>setCategory(e.target.value)} maxLength={64} placeholder={t("accounting.allSpending")}/></label>
  <label>{t("accounting.budgetAmount")}<input value={amount} inputMode="decimal" onChange={e=>setAmount(e.target.value)} maxLength={26}/></label>
  <footer>{row&&<button type="button" data-rf-variant="text" disabled={writes.busy||writes.unconfirmed} onClick={()=>void remove()}>{t("accounting.removeBudget")}</button>}
   <button type="submit" data-rf-variant="primary" disabled={!minor||minor<0||writes.busy||writes.unconfirmed}>{t("accounting.saveBudget")}</button>
  </footer>
 </form>;
}
