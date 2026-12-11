import {lazy,Suspense,useEffect,useState} from 'react';
import type {Invoke} from '@reeflat/contracts';
import {notify} from '../../../sdk/plugin/ui.js';
import {Icon} from '../../../sdk/plugin/icons-react';
import {allPages,type Text,type Writes} from './client';
import {BudgetList} from './LedgerTools';
import {addToMonth,decimal,emptyMonth,localDay,type Budget,type Currency,type Entry,type MonthlyTotals} from './model';

const CategoryChart=lazy(()=>import('./CategoryChart'));

export default function Report({invoke,month,revision,available,locked,writes,position,t}:{
 invoke:Invoke;month:string;revision:number;available:boolean;locked:boolean;writes:Writes;position:'bottom'|'center';t:Text;
}){
 const [loaded,setLoaded]=useState<{month:string;totals:Map<Currency,MonthlyTotals>;days:Map<Currency,Map<string,MonthlyTotals>>;budgets:Budget[]}>();
 const [failed,setFailed]=useState(false),[retry,setRetry]=useState(0);
 useEffect(()=>{
  if(!available)return;
  const controller=new AbortController();
  setFailed(false);
  void Promise.all([allPages<Entry>(invoke,'entries',{month},controller.signal),allPages<Budget>(invoke,'budgets',{month},controller.signal)]).then(([rows,budgets])=>{
   const totals=new Map<Currency,MonthlyTotals>(),days=new Map<Currency,Map<string,MonthlyTotals>>();
   for(const entry of rows){
    const total=totals.get(entry.currency)??emptyMonth();
    addToMonth(total,entry);
    totals.set(entry.currency,total);
    const dates=days.get(entry.currency)??new Map<string,MonthlyTotals>();
    const daily=dates.get(entry.day)??emptyMonth();
    addToMonth(daily,entry);
    dates.set(entry.day,daily);days.set(entry.currency,dates);
   }
   setLoaded({month,totals,days,budgets});
  }).catch(()=>{
   if(controller.signal.aborted)return;
   setFailed(true);
   notify(t("accounting.unableToReadTheReport"),{tone:'error',duration:4000,key:'accounting-report'});
  });
  return()=>controller.abort();
 },[invoke,month,revision,available,retry,t]);
 if(failed&&(!loaded||loaded.month!==month))return <button type="button" data-rf-variant="text" onClick={()=>setRetry(v=>v+1)}>{t("accounting.reload")}</button>;
 if(!loaded||loaded.month!==month)return <p role="status" className="accounting-empty">{t("accounting.loadingReport")}</p>;
 const today=localDay();
 return <div className="accounting-report">
  {!loaded.totals.size&&<div className="accounting-empty" data-rf-ui="empty"><Icon name="reeflat-inbox" size={28}/><p>{t("accounting.noEntriesInThisMonth")}</p></div>}
  {Array.from(loaded.totals).map(([currency,totals])=><section key={currency} data-report-currency={currency}>
  <h3>{currency}</h3>
  <dl className="accounting-totals">
   <div><dt>{t("accounting.income")}</dt><dd data-report="income">{decimal(totals.income,currency)}</dd></div>
   <div><dt>{t("accounting.expenses")}</dt><dd data-report="expense">{decimal(totals.expense,currency)}</dd></div>
   <div><dt>{t("accounting.netIncome")}</dt><dd data-report="net">{decimal(totals.income-totals.expense,currency)}</dd></div>
   <div><dt>{t("accounting.transfers2")}</dt><dd data-report="transfers">{totals.transfers}</dd></div>
   {month===today.slice(0,7)&&<div><dt>{t("accounting.todaySSpending")}</dt><dd>{decimal(loaded.days.get(currency)?.get(today)?.expense??0n,currency)}</dd></div>}
  </dl>
  {!!totals.categories.size&&<Suspense fallback={null}><CategoryChart currency={currency} categories={totals.categories} label={t("accounting.spendingByCategory")}/></Suspense>}
  {totals.categories.size>0&&<ul className="accounting-categories">{[...totals.categories].sort((a,b)=>a[1]>b[1]?-1:a[1]<b[1]?1:0).map(([category,total])=>
   <li key={category}><span>{category}</span><strong>{decimal(total,currency)}</strong></li>)}</ul>}
  <details className="accounting-daily"><summary><Icon name="reeflat-chevron-right" size={14}/><span>{t("accounting.dailyIncomeAndExpenses")}</span></summary>
   <Suspense fallback={null}><CategoryChart currency={currency} days={loaded.days.get(currency)} month={month}
    income={t("accounting.income")} expense={t("accounting.expenses")} label={t("accounting.dailyIncomeAndExpenses")}/></Suspense>
  </details>
 </section>)}
 <BudgetList rows={loaded.budgets} month={month} totals={loaded.totals} t={t} writes={writes} locked={locked} position={position}/>
 </div>;
}
