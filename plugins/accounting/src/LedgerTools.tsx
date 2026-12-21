import {View,Text,signal,effect,cleanup} from "nsh";
import {DateInput} from "../../../apps/ui/DateControls";
import {Action,Check,Edit,Field,Footer,Row,Select,Title,Totals,accountOptions,confirm,secondary,sheet,type Ledger} from "./Controls";
import {currencies,kindLabels} from "./Forms";
import {allPages,version} from "./client";
import {decimal,localDay,toMinor,validDay,type Account,type Budget,type Currency,type DueBill,type MonthlyTotals,type Schedule} from "./model";

export function reconciliation(ctx:Ledger,account:Account,done:()=>void){
 const {writes,t}=ctx,locked=writes.locked,{statement,currency,accountId}=account,today=localDay();
 sheet(ctx,"accounting-statement",close=>{
  const day=signal(statement?.day??today),amount=signal(statement?decimal(statement.amountMinor,currency):""),valid=signal(true);
  const ledger=signal<{day:string;minor:bigint}|null>(null),error=signal(false);
  effect(()=>{
   const date=day();
   if(!valid()||writes.hasFlight())return;
   let live=true;cleanup(()=>live=false);
   error.set(false);
   void ctx.invoke<{balanceMinor:string}>("statement-balance",{accountId,day:date}).then(reply=>{
    if(live)ledger.set({day:date,minor:BigInt(reply.balanceMinor)});
   }).catch(()=>{if(live)error.set(true);});
  });
  const minor=()=>toMinor(amount(),currency),ready=()=>valid()&&!error()&&ledger()?.day===day();
  const difference=()=>ready()&&minor()!==null?ledger()!.minor-BigInt(minor()!):null;
  async function submit(undo=false){
   if(locked()||(!undo&&(difference()!==0n||day()>today)))return;
   if(await writes.submit("reconcile",{accountId,...version(account),...(undo?{undo:true}:{day:day(),amountMinor:minor()})})){
    close();await Promise.resolve();done();
   }
  }
  return <>
   <Title text={t("reconcileStatement")}/>
   <Field label={t("statementEndDate")}><DateInput label={t("statementEndDate")} locale={ctx.locale} touch={ctx.touch} min={statement?.day} max={today} disabled={locked()} value={day()} validity={valid.set} change={day.set}/></Field>
   <Field label={t("statementBalance")+" · "+currency}><Edit ctx={ctx} label={t("statementBalance")} value={amount()} change={amount.set} limit={26} disabled={locked()}/></Field>
   {ready()&&<Totals values={difference()===null?[[t("ledgerBalance"),decimal(ledger()!.minor,currency)]]:
    [[t("ledgerBalance"),decimal(ledger()!.minor,currency)],[t("difference"),decimal(difference()!,currency)]]}/>}
   {error()&&<Text role="status" style={secondary()}>{t("unableToCalculateTheBalance")}</Text>}
   <Footer>
    {statement&&<Action ctx={ctx} label={t("undoReconciliation")} disabled={locked()} press={()=>confirm(ctx,t("undoTheReconciliationToEditEntriesInThis"),"primary",()=>submit(true))}/>}
    <Action ctx={ctx} primary label={t("reconcile")} disabled={locked()||difference()!==0n} press={()=>submit()}/>
   </Footer>
  </>;
 });
}

function billForm(ctx:Ledger,row?:DueBill){
 const {writes,t}=ctx,locked=writes.locked;
 const id=writes.identity(row?.scheduleId),name=signal(row?.name??""),day=signal(row?.day??localDay()),valid=signal(true);
 const frequency=signal<Schedule["frequency"]>(row?.frequency??"monthly"),active=signal(row?.active??true),kind=signal<Schedule["kind"]>(row?.kind??"expense");
 const accountId=signal(row?.accountId??ctx.accounts().find(a=>!a.archived)?.accountId??""),targetId=signal(row?.targetId??"");
 const amount=signal(row?decimal(row.amountMinor,row.currency):""),category=signal(row?.category??"");
 const source=()=>ctx.accounts().find(a=>a.accountId===accountId());
 const targets=()=>ctx.accounts().filter(a=>!a.archived&&a.accountId!==accountId()&&a.currency===source()?.currency);
 const minor=()=>source()?toMinor(amount(),source()!.currency):null;
 const canSave=()=>name().trim()&&valid()&&validDay(day())&&(minor()??0)>0&&source()&&(!active()||!source()!.archived)&&
  (kind()==="transfer"?targets().some(a=>a.accountId===targetId())||!active()&&targetId():category().trim());
 sheet(ctx,"accounting-bill",close=>{
  async function save(){
   if(!canSave()||locked())return;
   if(await writes.submit("save-schedule",{...version(row),name:name().trim(),day:day(),frequency:frequency(),active:active(),kind:kind(),amountMinor:minor(),
    accountId:accountId(),...(kind()==="transfer"?{targetId:targetId()}:{category:category().trim()})},{field:"scheduleId",id}))close();
  }
  function remove(){
   if(row&&!row.hasHistory)confirm(ctx,t("removeThisRecurringBill"),"danger",async()=>{
    if(await writes.submit("save-schedule",{scheduleId:row.scheduleId,...version(row),remove:true}))close();
   });
  }
  return <>
   <Title text={t(row?"editRecurringBill":"addRecurringBill")}/>
   <Field label={t("billName")}><Edit ctx={ctx} label={t("billName")} focus value={name()} change={name.set} limit={80} disabled={locked()}/></Field>
   <Field label={t("amount")+(source()?" · "+source()!.currency:"")}><Edit ctx={ctx} label={t("amount")} decimal value={amount()} change={amount.set} limit={26} disabled={locked()}/></Field>
   <View class="flex-row" style={{gap:8}}>
    <View style={{flex:1}}><Field label={t("frequency")}><Select ctx={ctx} label={t("frequency")} value={frequency()} disabled={locked()||row?.hasHistory}
     options={(["weekly","monthly","yearly"] as const).map(key=>[key,t(key)])} change={value=>frequency.set(value as Schedule["frequency"])}/></Field></View>
    <View style={{flex:1}}><Field label={t("firstDate")}><DateInput locale={ctx.locale} touch={ctx.touch} label={t("firstDate")} disabled={locked()||row?.hasHistory} value={day()} change={day.set} validity={valid.set}/></Field></View>
   </View>
   <Field label={t("entryType")}><Select ctx={ctx} label={t("entryType")} disabled={locked()} value={kind()} options={(["expense","income","transfer"] as const).map(key=>[key,t(kindLabels[key])])}
    change={value=>kind.set(value as Schedule["kind"])}/></Field>
   <Field label={t("account")}><Select ctx={ctx} label={t("account")} disabled={locked()} value={accountId()} options={[["",t("chooseAnAccount")],...accountOptions(ctx.accounts().filter(a=>!a.archived||a.accountId===row?.accountId))]}
    change={value=>{accountId.set(value);targetId.set("");}}/></Field>
   {kind()==="transfer"?<Field label={t("toAccount")}><Select ctx={ctx} label={t("toAccount")} disabled={locked()} value={targetId()} options={[["",t("chooseAnAccount")],...accountOptions(targets())]} change={targetId.set}/></Field>:
    <Field label={t("category")}><Edit ctx={ctx} label={t("category")} disabled={locked()} value={category()} change={category.set}/></Field>}
   {row&&<Check ctx={ctx} label={t("active2")} value={active()} change={active.set} disabled={locked()}/>}
   <Footer>
    {row&&!row.hasHistory&&<Action ctx={ctx} label={t("removeBill")} disabled={locked()} press={remove}/>}
    <Action ctx={ctx} primary label={t("saveBill")} disabled={!canSave()||locked()} press={save}/>
   </Footer>
  </>;
 });
}
export function Bills(p:{ctx:Ledger}){
 const {ctx}=p,{writes,t}=ctx,today=localDay(),rows=signal<DueBill[]>([]),error=signal(false);
 effect(()=>{
  ctx.revision();
  if(!ctx.active())return;
  let live=true;cleanup(()=>live=false);
  void allPages<DueBill>(ctx.invoke,"schedules",{},()=>live).then(result=>{if(live){rows.set(result);error.set(false);}}).catch(()=>{if(live)error.set(true);});
 });
 function record(bill:DueBill){
  const {nextDay,scheduleId}=bill;
  if(!nextDay||nextDay>today||writes.locked())return;
  confirm(ctx,bill.name+" · "+nextDay+" · "+decimal(bill.amountMinor,bill.currency)+" "+bill.currency,"primary",()=>
   writes.submit("post-schedule",{scheduleId,...version(bill),day:nextDay,postingDay:today},
    {field:"entryId",id:writes.identity("",scheduleId+":"+nextDay)}),t("postBill"));
 }
 return <View style={{paddingVertical:8}}>
  <Action ctx={ctx} label={t("addRecurringBill")} disabled={writes.locked()} press={()=>billForm(ctx)}/>
  {rows().map(row=><Row title={row.name} amount={decimal(row.amountMinor,row.currency)+" "+row.currency} open={()=>billForm(ctx,row)}
   detail={(ctx.accounts().find(a=>a.accountId===row.accountId)?.name??row.currency)+" · "+(row.active?row.nextDay??t("noLaterDate"):t("paused"))}>
   {row.nextDay&&row.nextDay<=today&&<Action ctx={ctx} row label={t("post")} disabled={writes.locked()} press={()=>record(row)}/>}
  </Row>)}
  {error()?<Action ctx={ctx} label={t("reloadBills")} press={ctx.reload}/>:!rows().length&&<Text style={{...secondary(),paddingVertical:16}}>{t("noRecurringBills")}</Text>}
 </View>;
}
function budgetForm(ctx:Ledger,month:string,row?:Budget){
 const {writes,t}=ctx,locked=writes.locked,id=writes.identity(row?.budgetId);
 const currency=signal<Currency>(row?.currency??"CNY"),category=signal(row?.category??""),amount=signal(row?decimal(row.amountMinor,row.currency):"");
 const minor=()=>toMinor(amount(),currency());
 sheet(ctx,"accounting-budget",close=>{
  async function save(){
   if((minor()??0)<=0||locked())return;
   if(await writes.submit("save-budget",{...version(row),month,currency:currency(),amountMinor:minor(),...(category().trim()?{category:category().trim()}:{})},{field:"budgetId",id}))close();
  }
  function remove(){
   if(row)confirm(ctx,t("removeThisBudget"),"danger",async()=>{
    if(await writes.submit("save-budget",{budgetId:row.budgetId,...version(row),remove:true}))close();
   });
  }
  return <>
   <Title text={t("monthlyBudget")+" · "+month}/>
   <Field label={t("currency")}><Select ctx={ctx} label={t("currency")} value={currency()} disabled={locked()} options={currencies} change={value=>currency.set(value as Currency)}/></Field>
   <Field label={t("category")}><Edit ctx={ctx} label={t("category")} value={category()} change={category.set} disabled={locked()} placeholder={t("allSpending")}/></Field>
   <Field label={t("budgetAmount")}><Edit ctx={ctx} label={t("budgetAmount")} value={amount()} change={amount.set} decimal limit={26} disabled={locked()}/></Field>
   <Footer>
    {row&&<Action ctx={ctx} label={t("removeBudget")} disabled={locked()} press={remove}/>}
    <Action ctx={ctx} primary label={t("saveBudget")} disabled={(minor()??0)<=0||locked()} press={save}/>
   </Footer>
  </>;
 });
}
export function BudgetList(p:{ctx:Ledger;month:string;rows:Budget[];totals:Map<Currency,MonthlyTotals>}){
 const {ctx}=p,{t}=ctx;
 return <View style={{paddingVertical:8}}>
  <Action ctx={ctx} label={t("setBudget")} disabled={ctx.writes.locked()} press={()=>budgetForm(ctx,p.month)}/>
  {p.rows.map(row=>{
   const summary=p.totals.get(row.currency);
   const spent=row.category?summary?.categories.get(row.category)??0n:summary?.expense??0n;
   const remaining=BigInt(row.amountMinor)-spent;
   return <Row title={(row.category??t("totalMonthlyBudget"))+" · "+row.currency} detail={t("used")+" "+decimal(spent,row.currency)+" / "+decimal(row.amountMinor,row.currency)}
    amount={t(remaining<0n?"over":"left")+" "+decimal(remaining<0n?-remaining:remaining,row.currency)} open={()=>budgetForm(ctx,p.month,row)}/>;
  })}
 </View>;
}
