import {View,Text,signal,effect,cleanup,type Signal} from "nsh";
import {revalidation,coldIndicator} from "../../../apps/ui/shared-controls";
import {CategoryChart} from "../../../apps/ui/CategoryChart";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {allPages,summarize} from "./client";
import {Action,Disclosure,Empty,Totals,secondary,type Ledger} from "./Controls";
import {BudgetList} from "./LedgerTools";
import {localDay,decimal,type Entry,type Budget,type Currency} from "./model";

type ReportPage=ReturnType<typeof summarize>&{month:string;budgets:Budget[]};
export function Report(p:{ctx:Ledger;month:string}){
 const {ctx}=p,{t}=ctx,today=localDay();
 const expanded=new Map<Currency,Signal<boolean>>();
 const loaded=signal<ReportPage|null>(null),failed=signal(false);
 const refresh=revalidation(),cold=coldIndicator(()=>loaded()?.month!==p.month&&!failed());
 effect(()=>{
  const month=p.month;
  ctx.revision();
  if(!ctx.active())return;
  let live=true;cleanup(()=>live=false);
  failed.set(false);
  void refresh(month,()=>Promise.all([allPages<Entry>(ctx.invoke,"entries",{month},()=>live),allPages<Budget>(ctx.invoke,"budgets",{month},()=>live)])
   .then(([rows,budgets])=>{if(live)loaded.set({month,budgets,...summarize(rows,false)});})
   .catch(()=>{if(live){failed.set(true);ctx.tell("unableToReadTheReport");}}));
 });
 function render(page:ReportPage){
  const {month,totals,budgets}=page;
  return <View style={{paddingVertical:12,gap:12}}>
   {!totals.size&&<Empty label={t("noEntriesInThisMonth")}/>}
   {[...totals].map(([currency,total])=>{
    if(!expanded.has(currency))expanded.set(currency,signal(false));
    const days=page.days.get(currency)??new Map(),net=total.income-total.expense;
    const values:[string,string,string?][]=[[t("income"),decimal(total.income,currency),theme().success],[t("expenses"),decimal(total.expense,currency),theme().danger],
     [t("netIncome"),decimal(net,currency),theme().text],[t("transfers2"),String(total.transfers)]];
    if(month===today.slice(0,7))values.push([t("todaySSpending"),decimal(days.get(today)?.expense??0n,currency)]);
    return <View>
     <Text style={{fontSize:16.38,fontWeight:600,lineHeight:25,color:theme().text}}>{currency}</Text>
     <Totals values={values}/>
     {total.categories.size>0&&<CategoryChart currency={currency} categories={total.categories} label={t("spendingByCategory")}/>}
     {[...total.categories].sort((a,b)=>a[1]>b[1]?-1:a[1]<b[1]?1:0).map(([name,value])=>
      <View class="flex-row" style={{gap:4,paddingVertical:4}}>
       <Text style={{flex:1,fontSize:14,lineHeight:21,color:theme().text}}>{name}</Text>
       <Text style={{textAlign:"right",fontVariant:"tabular-nums",fontSize:14,lineHeight:21,fontWeight:600,color:theme().text}}>{decimal(value,currency)}</Text>
      </View>)}
     <Disclosure ctx={ctx} label={t("dailyIncomeAndExpenses")} expanded={expanded.get(currency)}>
      <CategoryChart testID={"trend-"+currency} currency={currency} days={days} month={month} income={t("income")} expense={t("expenses")} label={t("dailyIncomeAndExpenses")}/>
     </Disclosure>
    </View>;
   })}
   <BudgetList ctx={ctx} rows={budgets} month={month} totals={totals}/>
  </View>;
 }
 return <View>{loaded()?.month===p.month?render(loaded()!):failed()?<Action ctx={ctx} label={t("reload")} press={ctx.reload}/>:cold()?<Text style={secondary()}>{t("loadingReport")}</Text>:null}</View>;
}
