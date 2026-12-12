import {lazy,Suspense,useCallback,useEffect,useLayoutEffect,useMemo,useRef,useState} from 'react';
import type {Invoke,ViewLifecycle} from '@reeflat/contracts';
import {DialogTrigger,type DialogControl} from '../../../../sdk/plugin/dialog-react';
import {Icon} from '../../../../sdk/plugin/icons-react';
import {notify} from '../../../../sdk/plugin/ui.js';
import {AccountForm,EntryForm,accountDraft,accountLabels,categories,entryDraft,kindLabels} from '../Forms';
import {allPages,read,useLedgerWrites,type Text} from '../client';
import {translate} from '../../i18n/messages.mts';
import {Bills,Reconciliation} from '../LedgerTools';
import {addToMonth,balances,decimal,emptyMonth,localDay,type Account,type Currency,type Entry,type MonthlyTotals,type Page,type Part} from '../model';
import '../view.css';

const LedgerReport=lazy(()=>import('../Report'));
type Tab='entries'|'accounts'|'report'|'bills';
interface Props {invoke:Invoke;locale:'zh'|'en';available:boolean;active?:boolean;readOnly:boolean;contentRevision:number;lifecycle:ViewLifecycle}
export default function AccountingView({invoke,locale,available,active=true,readOnly,contentRevision,lifecycle}:Props){
 const t=useCallback<Text>((key, parameters)=>translate(locale,key,parameters),[locale]);
 const root=useRef<HTMLElement>(null),lastAccount=useRef(''),counter=useRef(0);
 const entryDialog=useRef<DialogControl|null>(null),accountDialog=useRef<DialogControl|null>(null);
 const entryTarget=useRef<Entry|null>(null),accountTarget=useRef<Account|null>(null);
 const seenReport=useRef(false);
 const [compact,setCompact]=useState(false),[tab,setTab]=useState<Tab>('entries'),[month,setMonth]=useState(()=>localDay().slice(0,7));
 const [accountFilter,setAccountFilter]=useState(''),[categoryFilter,setCategoryFilter]=useState(''),[category,setCategory]=useState('');
 const [fromDay,setFromDay]=useState(''),[untilDay,setUntilDay]=useState('');
 const [accounts,setAccounts]=useState<Account[]>([]);
 const [entries,setEntries]=useState<{key:string;page:Page<Entry>}>();
 const [loadError,setLoadError]=useState(false),[loading,setLoading]=useState(false),[revision,setRevision]=useState(0);
 const [entry,setEntry]=useState(()=>entryDraft()),[account,setAccount]=useState(()=>accountDraft());
 const changeEntry=useCallback((patch:Partial<typeof entry>)=>setEntry(value=>({...value,...patch})),[]);
 const changeAccount=useCallback((patch:Partial<typeof account>)=>setAccount(value=>({...value,...patch})),[]);
 const changed=useCallback(()=>setRevision(value=>value+1),[]);
 const writes=useLedgerWrites(invoke,available,readOnly,t,changed);
 const locked=!available||readOnly||writes.busy||writes.unconfirmed;
 const readyAccounts=accounts.filter(row=>!row.archived);
 const negativeCount=readyAccounts.filter(row=>row.openingMinor+row.postedMinor<0).length;
 const names=new Map(accounts.map(row=>[row.accountId,row.name]));
 const selected={...(fromDay||untilDay?{...(fromDay?{fromDay}:{}),...(untilDay?{untilDay}:{})}:{month}),
  ...(accountFilter?{accountId:accountFilter}:{}),...(category?{category}:{})};
 const scope=JSON.stringify(selected);
 const current=entries?.key===scope?entries.page:undefined;
 const periodTotals=useMemo(()=>{
  if(tab!=='entries'||!current?.items.length||current.nextCursor)return null;
  const totals=new Map<Currency,MonthlyTotals>();
  for(const entry of current.items){
   const total=totals.get(entry.currency)??emptyMonth();
   addToMonth(total,entry.kind==='refund'?{kind:'income',amountMinor:entry.amountMinor,category:null}:entry);
   totals.set(entry.currency,total);
  }
  return totals;
 },[current,tab]);
 const notifyLoad=useCallback((message:string)=>notify(message,{tone:'error',duration:4200,key:'accounting-read'}),[]);
 useLayoutEffect(()=>{
  if(!root.current)return;
  const observer=new ResizeObserver(([item])=>{if(item.contentRect.width)setCompact(item.contentRect.width<620);});
  observer.observe(root.current);return()=>observer.disconnect();
 },[]);
 useEffect(()=>{
  const timer=setTimeout(()=>setCategory(categoryFilter.trim()),150);
  return()=>clearTimeout(timer);
 },[categoryFilter]);
 useEffect(()=>{
  if(!available||!active)return;
  const controller=new AbortController();
  void allPages<Account>(invoke,'accounts',{},controller.signal).then(setAccounts).catch(()=>{
   if(!controller.signal.aborted)notifyLoad(t("accounting.unableToReadAccounts"));
  });
  return()=>controller.abort();
 },[invoke,available,active,revision,contentRevision,notifyLoad,t]);
 const query=useCallback(async(cursor?:string)=>{
  const attempt=++counter.current;
  setLoading(true);setLoadError(false);
  try{
   const page=await read<Page<Entry>>(invoke,'entries',{...JSON.parse(scope),...(cursor?{cursor}:{})});
   if(attempt!==counter.current)return;
   setEntries(previous=>({key:scope,page:cursor&&previous?.key===scope?{...page,items:[...previous.page.items,...page.items]}:page}));
  }catch{
   if(attempt!==counter.current)return;
   setLoadError(true);
   notifyLoad(t("accounting.unableToReadTransactions"));
  }finally{if(attempt===counter.current)setLoading(false);}
 },[invoke,scope,notifyLoad,t]);
 useEffect(()=>{
  if(available&&active&&tab==='entries')void query();
  return()=>{counter.current++;};
 },[query,revision,contentRevision,available,active,tab]);
 useEffect(()=>lifecycle.beforeRetire(async()=>!entry.dirty&&!account.dirty&&!writes.hasFlight()),[lifecycle,entry.dirty,account.dirty,writes]);
 const showEntry=(row:Entry)=>{
  if(entry.dirty&&entry.id!==row.entryId){
   notifyLoad(t("accounting.finishTheCurrentEntryDraftFirst"));
   return;
  }
  entryTarget.current=row;entryDialog.current?.open();
 };
 const showAccount=(row:Account)=>{
  if(account.dirty&&account.id!==row.accountId){
   notifyLoad(t("accounting.finishTheCurrentAccountDraftFirst"));
   return;
  }
  accountTarget.current=row;accountDialog.current?.open();
 };
 async function showRefund(source:Entry){
  try{
   const parts=(await read<Part[]>(invoke,'refund-balance',{entryId:source.entryId})).filter(part=>part.amountMinor>0);
   if(!parts.length){notifyLoad(t("accounting.thisExpenseIsFullyRefunded"));return;}
   const amount=parts.reduce((total,part)=>total+part.amountMinor,0);
   setEntry(current=>current.dirty||current.record?.entryId!==source.entryId?current:{...entryDraft(),kind:'refund',accountId:source.accountId,refundOf:source.entryId,dirty:true,
    amount:decimal(amount,source.currency),category:parts.length===1?parts[0].category:'',
    parts:parts.length>1?parts.map(part=>({category:part.category,amount:decimal(part.amountMinor,source.currency)})):[],
    refundCategories:parts.map(part=>part.category)});
  }catch{notifyLoad(t("accounting.unableToReadTheRefundableBalance"));}
 }
 function resetEntry(accountId:string){
  lastAccount.current=accountId;
  setEntry(entryDraft(null,accountId));
  entryDialog.current?.close();
 }
 function resetAccount(){
  setAccount(accountDraft());accountDialog.current?.close();
 }
 async function check(){
  const outcome=await writes.check(), id=outcome?.entityId;
  if(outcome?.outcome!=='confirmed')return;
  if(id===entry.id)resetEntry(entry.accountId);
  if(id===account.id)resetAccount();
 }
 function accountRows(items:Account[]){
  return <ul className="accounting-list" aria-label={t("accounting.accounts2")}>
   {items.map(row=><li key={row.accountId}><button type="button" data-rf-variant="ghost" onClick={()=>showAccount(row)}>
    <span className="accounting-row-main"><strong>{row.name}</strong><small>{t(accountLabels[row.kind])}
     {row.statement&&' · '+t("accounting.reconciledThrough")+' '+row.statement.day}</small></span>
    <strong data-negative={row.openingMinor+row.postedMinor<0||undefined}>{decimal(row.openingMinor+row.postedMinor,row.currency)} {row.currency}</strong>
   </button></li>)}
  </ul>;
 }
 const groupTotals=balances(readyAccounts.map(row=>({currency:row.currency,minor:row.openingMinor+row.postedMinor})));
 const dialog={position:compact?'bottom' as const:'center' as const,width:compact?undefined:480,beforeClose:()=>!writes.hasFlight()};
 if(tab==='report')seenReport.current=true;
 const entryButton=<DialogTrigger label={t("accounting.recordEntry")} control={entryDialog}
  onActivate={()=>{const desired=entryTarget.current;entryTarget.current=null;if(!entry.dirty)setEntry(entryDraft(desired,lastAccount.current));}}
  options={{...dialog,initialFocus:'[data-accounting-amount]'}} content={
   <EntryForm draft={entry} change={changeEntry} accounts={readyAccounts} locale={locale} t={t} locked={locked}
    writes={writes} check={check} refund={row=>void showRefund(row)} closed={resetEntry} discard={()=>setEntry(entryDraft(null,lastAccount.current))}/>
  }><Icon name="reeflat-add"/><span>{t("accounting.recordEntry")}</span></DialogTrigger>;
 const accountButton=<DialogTrigger label={t("accounting.addAccount")} control={accountDialog}
  onActivate={()=>{const desired=accountTarget.current;accountTarget.current=null;if(!account.dirty)setAccount(accountDraft(desired));}}
  options={dialog} content={<><AccountForm draft={account} change={changeAccount} t={t} locked={locked}
   writes={writes} check={check} closed={resetAccount} discard={()=>setAccount(accountDraft())}/>
   {account.record&&<div className="accounting-secondary"><Reconciliation account={account.record} t={t}
    invoke={invoke} locked={locked||account.dirty} position={dialog.position} writes={writes} closeAccount={resetAccount}/></div>}
  </>}>
  <Icon name="reeflat-add"/><span>{t("accounting.addAccount")}</span>
 </DialogTrigger>;

 const rangeLabel=fromDay||untilDay?(fromDay||'…')+' – '+(untilDay||'…'):t("accounting.dateRange");
 return <section className="accounting" data-compact={compact||undefined} ref={root} aria-label={t("accounting.accounting")}>
  <header className="accounting-header">
   <nav aria-label={t("accounting.ledgerViews")}>
    {(['entries','accounts','report','bills'] as const).map((view,index)=>
     <button key={view} type="button" data-rf-variant="ghost" aria-current={tab===view?'page':undefined}
      onClick={()=>setTab(view)}>{[t("accounting.transactions"),t("accounting.accounts3"),t("accounting.report"),t("accounting.bills")][index]}</button>)}
   </nav>
  </header>
  {(tab==='entries'||tab==='report')&&<div className="accounting-filters" data-entries={tab==='entries'}>
   <input aria-label={t("accounting.month")} type="month" value={month}
    onChange={event=>{if(event.target.value){setMonth(event.target.value);setFromDay('');setUntilDay('');}}}/>
   {tab==='entries'&&<>
    <select aria-label={t("accounting.filterAccounts")} value={accountFilter} onChange={event=>setAccountFilter(event.target.value)}>
     <option value="">{t("accounting.allAccounts")}</option>
     {accounts.map(row=><option key={row.accountId} value={row.accountId}>{row.name} · {row.currency}</option>)}
    </select>
    <input aria-label={t("accounting.filterCategories")} list="accounting-filter-categories" placeholder={t("accounting.category")} value={categoryFilter} maxLength={64} onChange={event=>setCategoryFilter(event.target.value)}/>
    <datalist id="accounting-filter-categories">{categories.map(key=>t(key)).map(name=><option key={name} value={name}/>)}</datalist>
    <details className="accounting-range">
     <summary title={rangeLabel}><Icon name="reeflat-calendar" size={16}/><span>{rangeLabel}</span><Icon name="reeflat-chevron-down" size={14}/></summary>
     <div className="accounting-range-fields accounting-inline">
      <label>{t("accounting.fromDate")}<input type="date" value={fromDay} max={untilDay||undefined} onChange={event=>setFromDay(event.target.value)}/></label>
      <label>{t("accounting.throughDate")}<input type="date" value={untilDay} min={fromDay||undefined} onChange={event=>setUntilDay(event.target.value)}/></label>
      {(fromDay||untilDay)&&<button type="button" data-rf-variant="text" onClick={()=>{setFromDay('');setUntilDay('');}}>{t("accounting.showMonth")}</button>}
     </div>
    </details>
   </>}
  </div>}
  <div className="accounting-body">
   {negativeCount>0&&(tab==='entries'||tab==='accounts')&&<div role="status" className="accounting-negative">
    <Icon name="reeflat-warning" size={16}/><span>{t("accounting.negativeBalance",[negativeCount])}</span>
    {tab==='entries'&&<button type="button" data-rf-variant="text" onClick={()=>setTab('accounts')}>{t("accounting.reviewAccounts")}</button>}
   </div>}
   {tab==='entries'&&<>
    {periodTotals&&<div className="accounting-period-summary">{[...periodTotals].map(([currency,{income,expense}])=><div key={currency}>
     <strong>{currency}</strong>
     <span>{t("accounting.income")} <strong data-report="income">{income>0n&&'+'}{decimal(income,currency)}</strong></span>
     <span>{t("accounting.expenses")} <strong data-report="expense">{expense>0n&&'−'}{decimal(expense,currency)}</strong></span>
     <span>{t("accounting.netIncome")} <strong>{decimal(income-expense,currency)}</strong></span>
    </div>)}</div>}
    <ul className="accounting-list" aria-label={t("accounting.monthlyTransactions")}>
     {(current?.items??[]).map(row=><li key={row.entryId}>
      <button type="button" data-rf-variant="ghost" onClick={()=>showEntry(row)}>
       <span className="accounting-row-main">
        <strong>{row.parts?.map(part=>part.category).join(' · ')||row.category||t(kindLabels[row.kind])}</strong>
        <small>{row.day.slice(5)} · {names.get(row.accountId)??row.currency}
         {row.targetId&&' → '+(names.get(row.targetId)??row.currency)}{row.kind==='refund'&&' · '+t("accounting.refund")}{row.memo&&' · '+row.memo}</small>
       </span>
       <strong data-entry-kind={row.kind}>{row.kind==='expense'?'−':row.kind==='income'||row.kind==='refund'?'+':''}{decimal(row.amountMinor,row.currency)} {row.currency}</strong>
      </button>
     </li>)}
    </ul>
    {current?.nextCursor&&<button type="button" data-rf-variant="text" disabled={loading} onClick={()=>void query(current.nextCursor??undefined)}>{t("accounting.moreTransactions")}</button>}
    {!current?.items.length&&(loading||loadError?<p role="status" className="accounting-empty">{loading?t("accounting.loadingTransactions")
     :<button type="button" data-rf-variant="text" onClick={()=>void query()}>{t("accounting.reload")}</button>}</p>:
     <div className="accounting-empty" data-rf-ui="empty" role="status">
      <Icon name="reeflat-inbox" size={28}/>
      <p>{fromDay||untilDay?t("accounting.noTransactionsInThisDateRange"):t("accounting.noTransactionsThisMonth")}</p>
     </div>)}
   </>}
   {tab==='accounts'&&<>
    <div className="accounting-balances">{[...groupTotals].map(([currency,total])=><section key={currency} data-accounting-currency={currency}>
     <h3>{currency}</h3>
     <dl className="accounting-totals">
      <div><dt>{t("accounting.assets")}</dt><dd data-balance="assets">{decimal(total.assets,currency)}</dd></div>
      <div><dt>{t("accounting.liabilities")}</dt><dd data-balance="liabilities">{decimal(total.liabilities,currency)}</dd></div>
      <div><dt>{t("accounting.netWorth")}</dt><dd data-balance="net" data-negative={total.assets<total.liabilities||undefined}>{decimal(total.assets-total.liabilities,currency)}</dd></div>
     </dl>
    </section>)}</div>
    {accountRows(readyAccounts)}
    {accounts.some(row=>row.archived)&&<details className="accounting-archive"><summary><Icon name="reeflat-chevron-right" size={14}/><span>{t("accounting.archivedAccounts")}</span></summary>
     {accountRows(accounts.filter(row=>row.archived))}
    </details>}
    {!readyAccounts.length&&<div className="accounting-empty" data-rf-ui="empty"><Icon name="reeflat-account" size={28}/><p>{t("accounting.addAnAccountToSaveYourFirstEntry")}</p></div>}
   </>}
   {seenReport.current&&<div hidden={tab!=='report'}><Suspense fallback={<p role="status" className="accounting-empty">{t("accounting.openingReport")}</p>}>
    <LedgerReport invoke={invoke} month={month} revision={revision+contentRevision} available={available&&active&&tab==='report'} locked={locked}
     writes={writes} position={dialog.position} t={t}/>
   </Suspense></div>}
   <div hidden={tab!=='bills'}><Bills invoke={invoke} accounts={accounts} t={t} writes={writes} position={dialog.position}
    revision={revision+contentRevision} available={available&&active&&tab==='bills'} locked={locked}/></div>
  </div>
  <div className="accounting-actions">
   {writes.unconfirmed&&<span role="status">{t("accounting.saveUnconfirmed")} <button type="button" data-rf-variant="text" disabled={writes.busy||!available} onClick={()=>void check()}>{t("accounting.checkSave")}</button></span>}
   <div hidden={tab==='accounts'}>{entryButton}</div>
   <div hidden={tab!=='accounts'}>{accountButton}</div>
  </div>
 </section>;
}
