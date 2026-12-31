import {View,Text,Scroll,signal,computed,effect,cleanup,untracked} from "nsh";
import {streamWindow,StreamList,type WindowRequest} from "../../../../apps/ui/StreamList";
import {coldIndicator} from "../../../../apps/ui/shared-controls";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {feedback} from "../../../../apps/ui/Notifications";
import {Button,Icon,ring} from "../../../../apps/ui/ShellControls";
import {DateInput,MonthInput} from "../../../../apps/ui/DateControls";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {editorProtection} from "../../../../apps/ui/view-host";
import {translate} from "../../i18n/messages.mts";
import {Action,Disclosure,Pager,Edit,Empty,Field,Row,Select,Totals,accountOptions,categories,secondary,type Ledger} from "../Controls";
import {ledgerPage,ledgerWrites,periodTotals,type TextKey} from "../client";
import {ledgerForms,accountLabels,kindLabels} from "../Forms";
import {Bills,reconciliation} from "../LedgerTools";
import {Report} from "../Report";
import {decimal,localDay,type Currency,type MonthlyTotals,type Account,type Entry,type Page} from "../model";

const tabs=["transactions","accounts3","report","bills"] as const;
type Tab=typeof tabs[number];
const balance=(row:Account)=>BigInt(row.openingMinor)+BigInt(row.postedMinor);

export function AccountingView(p:ViewProps){
 const t=(key:TextKey,...args:number[])=>translate(p.locale,`accounting.${key}`,args);
 const width=signal(0),compact=()=>width()<620,touch=untracked(p.surface).mount!=="desktop";
 const tab=signal<Tab>("transactions"),month=signal(localDay().slice(0,7)),from=signal(""),until=signal(""),range=signal(false);
 const filter=signal(""),category=signal(""),accountId=signal("");
 const revision=signal(0),reload=()=>revision.set(revision()+1),invoke=p.session.operation;
 const indexed=signal(false),progress=signal(0),blocked=signal(""),busy=signal(false);
 const active=()=>p.available&&p.visible!==false,epoch=()=>revision()+p.contentRevision;
 const showProgress=coldIndicator(()=>busy());
 effect(()=>{
  epoch();
  if(!active()){if(!p.available)indexed.set(false);return;}
  let live=true;cleanup(()=>live=false);
  busy.set(true);blocked.set("");
  void (async()=>{
   let processed=0;
   while(live){
    const reply=await invoke<{pending:boolean;processed:number;batch?:{rejected?:number}}>("prepare");
    if(!live)return;
    if(reply.batch?.rejected){blocked.set(t("rejectedRow",reply.batch.rejected));return;}
    processed+=reply.processed;progress.set(processed);
    if(!reply.pending){indexed.set(true);return;}
    await new Promise<void>(resolve=>setTimeout(resolve,0));
   }
  })().catch(()=>{if(live)blocked.set(t("unableToReadTransactions"));}).finally(()=>{if(live)busy.set(false);});
 });
 const readable=()=>active()&&indexed()&&!blocked()&&!busy();
 const accountPage=ledgerPage<Account>(invoke,"accounts",readable,epoch);
 const pinned=signal<Account[]>([]);
 const accounts=computed(()=>[...pinned().filter(row=>!accountPage.rows().some(item=>item.accountId===row.accountId)),...accountPage.rows()]);
 const tell=(key:TextKey)=>feedback.show(t(key),{tone:"error",duration:4500,key:"accounting"});
 const writes=ledgerWrites(invoke,()=>!p.available||p.readOnly||!!blocked(),tell,reload);
 const retainAccounts=(ids:string[])=>pinned.set(accounts().filter(row=>[...ids,accountId()].includes(row.accountId)));
 const ctx:Ledger={t,touch,compact,invoke,writes,accountPage,accounts,retainAccounts,ensureAccounts,tell,reload,revision:epoch,
  get locale(){return p.locale;},active:readable,check:async()=>{
   const result=await writes.check();
   if(result?.outcome==="confirmed")forms.confirmed(result.entityId);
  }};
 const forms=ledgerForms(ctx,(row,done)=>reconciliation(ctx,row,done));
 const protect=editorProtection(),dirty=()=>forms.dirty()||writes.hasFlight();
 effect(()=>protect(dirty()));cleanup(()=>protect(false));
 p.session.bind(async target=>{
  if(target.create){if(dirty())throw Error("cancelled");forms.showEntry();}
 },async()=>!dirty(),async()=>dirty(),()=>!dirty());
 const canRecover=computed(()=>p.available&&!p.readOnly);
 effect(()=>{
  if(!canRecover())return;
  let active=true;cleanup(()=>active=false);
  void writes.recover(()=>active).catch(()=>{if(active)tell("unableToReadTheSaveStatus");});
 });
 const assets=ledgerPage<{keys:[Currency,boolean];count:number;sum:string}>(invoke,"assets",readable,epoch);
 const negative=()=>assets.rows().reduce((total,row)=>total+(row.keys[1]?row.count:0),0);
 const positions=computed(()=>{
  const byCurrency=new Map<Currency,{assets:bigint;liabilities:bigint}>();
  for(const {keys:[currency,debts],sum} of assets.rows()){
   const total=byCurrency.get(currency)??{assets:0n,liabilities:0n};
   if(debts)total.liabilities-=BigInt(sum);else total.assets+=BigInt(sum);
   byCurrency.set(currency,total);
  }
  return byCurrency;
 });
 effect(()=>{
  const text=filter().trim(),timer=setTimeout(()=>category.set(text),150);
  cleanup(()=>clearTimeout(timer));
 });
 const ready=computed(()=>accountPage.rows().filter(row=>!row.archived));
 const selected=computed(()=>JSON.stringify({...(from()||until()?{...(from()?{fromDay:from()}:{}),...(until()?{untilDay:until()}:{})}:{month:month()}),
  ...(accountId()?{accountId:accountId()}:{}),...(category()?{category:category()}:{})}));
 const ledger=streamWindow<Entry,Page<Entry>>(row=>row.entryId),current=ledger.page,failed=ledger.error,loading=ledger.busy;
 const totals=signal<Map<Currency,MonthlyTotals>>();
 const cold=coldIndicator(()=>loading()&&!current());
 let last="";
 effect(()=>{
  ctx.revision();
  if(!p.available){ledger.reset();pinned.set([]);return;}
  if(!readable()||tab()!=="transactions")return;
  const scope=selected(),filter=JSON.parse(scope);
  let live=true;
  cleanup(()=>{live=false;ledger.cancel();});
  const read=({cursor,around}:WindowRequest)=>invoke<Page<Entry>>("entries",{...filter,cursor,around});
  if(scope===last)void ledger.refresh(read);
  else{last=scope;totals.set(undefined);void ledger.start(read);}
  void periodTotals(invoke,filter,false,()=>live).then(reply=>{if(live)totals.set(reply.totals);})
   .catch(()=>{if(live)tell("unableToReadTheReport");});
 });
 async function ensureAccounts(row:Pick<Entry,"accountId"|"targetId">){
  const missing=[row.accountId,row.targetId].filter((key):key is string=>!!key&&!accounts().some(account=>account.accountId===key));
  try{
   const additions=await Promise.all(missing.map(id=>invoke<Page<Account>>("accounts",{id})));
   if(!readable())return false;
   const choices=new Map(accounts().map(account=>[account.accountId,account]));
   for(const page of additions)for(const account of page.items)choices.set(account.accountId,account);
   if(missing.some(key=>!choices.has(key)))throw Error("missing_account");
   pinned.set([...choices.values()].filter(a=>[accountId(),row.accountId,row.targetId].includes(a.accountId)));
   return true;
  }catch{tell("unableToReadAccounts");return false;}
 }
 async function openEntry(row:Entry){
  if(await ensureAccounts(row))forms.showEntry(row);
 }
 function actions(){
  return <View class="flex-row items-center justify-end" style={{paddingHorizontal:compact()?8:12,paddingVertical:4,gap:8,borderTopWidth:compact()?1:0,borderColor:theme()["border-soft"]}}>
   {writes.unconfirmed()&&<>
    <Text role="status" style={{fontSize:14,color:theme().text}}>{t("saveUnconfirmed")}</Text>
    <Action ctx={ctx} row label={t("checkSave")} disabled={writes.hasFlight()||!p.available} press={ctx.check}/>
   </>}
   <Button variant="primary" icon="reeflat-add" height={touch?48:compact()?44:36} label={t(tab()==="accounts3"?"addAccount":"recordEntry")} press={()=>tab()==="accounts3"?forms.showAccount():forms.showEntry()}/>
  </View>;
 }
 function clear(){from.set("");until.set("");}
 function filters(){
  const label=()=>from()||until()?(from()||"…")+" – "+(until()||"…"):t("dateRange");
  const size=(limit:number)=>({flexBasis:limit,flexShrink:1,minWidth:0});
  return <View class="flex-row" style={{padding:12,gap:8,maxWidth:failed()&&width()>=1024?width()-384:undefined,paddingTop:failed()&&width()<1024?46:12,flexWrap:compact()?"wrap":"nowrap"}}>
   <View style={tab()==="report"?{width:160}:compact()?{flexDirection:"row",width:"100%",gap:8}:{flexDirection:"row",...size(376),gap:8}}>
    <View style={tab()==="report"?{}:compact()?{flex:1}:size(160)}>
     <MonthInput soft locale={ctx.locale} touch={touch} label={t("month")} value={month()} change={value=>{month.set(value);clear();}}/>
    </View>
    {tab()==="transactions"&&<View style={compact()?{flex:1}:size(208)}>
     <Select ctx={ctx} pagedAccounts={[accountId()]} soft label={t("filterAccounts")} value={accountId()} options={[["",t("allAccounts")],...accountOptions(accounts())]} change={accountId.set}/>
    </View>}
   </View>
   {tab()==="transactions"&&<View class="flex-row" style={compact()?{width:"100%",gap:8}:{...size(392),gap:8}}>
    <View style={compact()?{flex:1}:size(144)}>
     <Edit ctx={ctx} soft label={t("filterCategories")} placeholder={t("category")} options={categories.map(key=>t(key))} value={filter()} change={filter.set}/>
    </View>
    <View style={compact()?{flex:1}:size(240)}>
     <View role="button" accessibilityLabel={label()} focusable focusVisibleStyle={ring()} class="flex-row items-center" onPress={()=>range.set(!range())}
      style={{borderWidth:1,borderColor:theme()[range()?"input-focus-border":"border-soft"],backgroundColor:theme()[range()?"input-bg":"surface-soft"],height:touch?44:36,paddingHorizontal:10,borderRadius:6,gap:8}}>
      <Icon name="reeflat-calendar" size={16} color={theme()["text-secondary"]}/>
      <Text style={{fontSize:14,flex:1,numberOfLines:1,textOverflow:"ellipsis",color:theme()["text-secondary"]}}>{label()}</Text>
      <Icon name={range()?"reeflat-chevron-up":"reeflat-chevron-down"} size={14} color={theme()["text-secondary"]}/>
     </View>
     {range()&&<View class="flex-row items-end" style={{marginTop:8,columnGap:8,rowGap:touch?4:8,flexWrap:"wrap"}}>
      <View style={{flexGrow:1,flexBasis:touch?114:112}}><Field small label={t("fromDate")}><DateInput label={t("fromDate")} locale={ctx.locale} touch={touch} allowEmpty max={until()} value={from()} change={from.set}/></Field></View>
      <View style={{flexGrow:1,flexBasis:touch?114:112}}><Field small label={t("throughDate")}><DateInput label={t("throughDate")} locale={ctx.locale} touch={touch} allowEmpty min={from()} value={until()} change={until.set}/></Field></View>
      {!!(from()||until())&&<Action ctx={ctx} label={t("showMonth")} press={clear}/>}
     </View>}
    </View>
   </View>}
  </View>;
 }
 function period(rows:Map<Currency,MonthlyTotals>){
  return <View class="flex-row" style={{flexWrap:"wrap",paddingHorizontal:12,paddingVertical:8,rowGap:4,columnGap:24,borderRadius:8,backgroundColor:theme()["surface-soft"]}}>
   {[...rows].map(([currency,{income,expense}])=><View class="flex-row" style={{flexWrap:"wrap",maxWidth:"100%",rowGap:4,columnGap:12}}>
    <Text style={{...secondary(),fontWeight:500}}>{currency}</Text>
    {([["income",income,income>0n?"+":"",theme().success],["expenses",expense,expense>0n?"−":"",theme().danger],["netIncome",income-expense,"",theme()["text-secondary"]]] as const).map(([key,value,sign,color])=>
     <View class="flex-row"><Text style={secondary()}>{t(key)+"\u00a0"}</Text><Text style={{...secondary(),color,fontWeight:500,fontVariant:"tabular-nums"}}>{sign+decimal(value,currency)}</Text></View>)}
   </View>)}
  </View>;
 }
 function entries(){
  const name=(id:string)=>accounts().find(row=>row.accountId===id)?.name;
  return <View class="flex-1" style={{paddingHorizontal:12}}>
   {!ledger.rows().length&&(!current()?cold()?<Text style={secondary()}>{t("loadingTransactions")}</Text>:null:
    <Empty label={t(from()||until()?"noTransactionsInThisDateRange":"noTransactionsThisMonth")}/>)}
   {!!ledger.rows().length&&<StreamList rows={ledger.rows()} identify={row=>row.entryId} estimatedItemSize={64}
    enabled={readable()} onEnd={ledger.next} onStart={ledger.previous} onVisible={ledger.mark}
    header={()=>totals()?.size?period(totals()!):null}
    render={row=><Row title={row.parts?.map(part=>part.category).join(" · ")||row.category||t(kindLabels[row.kind])}
     detail={row.day.slice(5)+" · "+(name(row.accountId)??row.currency)+(row.targetId?" → "+(name(row.targetId)??row.currency):"")+(row.kind==="refund"?" · "+t("refund"):"")+(row.memo?" · "+row.memo:"")}
     amount={(row.kind==="expense"?"−":row.kind==="income"||row.kind==="refund"?"+":"")+decimal(row.amountMinor,row.currency)+" "+row.currency}
     color={row.kind==="expense"?theme().danger:row.kind==="income"||row.kind==="refund"?theme().success:theme().text} open={()=>void openEntry(row)}/>}/>}
   {!!failed()&&<Action ctx={ctx} label={t("reload")} press={ledger.retry}/>}
  </View>;
 }
 function accountRows(rows:Account[]){
  return rows.map(row=><Row title={row.name} detail={t(accountLabels[row.kind])+(row.statement?" · "+t("reconciledThrough")+" "+row.statement.day:"")}
   amount={decimal(balance(row),row.currency)+" "+row.currency} color={balance(row)<0n?theme().danger:theme().text} open={()=>forms.showAccount(row)}/>);
 }
 function accountList(){
  return <>
   <View style={{gap:12,paddingVertical:12}}>
    {[...positions()].map(([currency,total])=><View>
     <Text style={{...secondary(),fontWeight:600}}>{currency}</Text>
     <Totals values={[[t("assets"),decimal(total.assets,currency)],[t("liabilities"),decimal(total.liabilities,currency)],
      [t("netWorth"),decimal(total.assets-total.liabilities,currency),total.assets<total.liabilities?theme().danger:theme().text]]}/>
    </View>)}
   </View>
   {accountRows(ready())}
   {accountPage.rows().some(a=>a.archived)&&<View style={{paddingVertical:8}}><Disclosure ctx={ctx} label={t("archivedAccounts")}>{accountRows(accountPage.rows().filter(a=>a.archived))}</Disclosure></View>}
   <Pager ctx={ctx} page={accountPage}/>
   {assets.error()&&<Action ctx={ctx} label={t("reload")} press={reload}/>}
   {accountPage.current()?.totalCount===0&&<Empty account label={t("addAnAccountToSaveYourFirstEntry")}/>}
  </>;
 }
 const center=()=>!negative()&&tab()==="accounts3"&&accountPage.current()?.totalCount===0;
 return <View class="flex-1" style={{backgroundColor:theme().surface,overflow:"hidden"}} onLayout={event=>width.set(event.bounds.size.width)}>
  <View class="flex-row" style={{borderBottomWidth:1,borderColor:theme()["border-soft"]}}>
   <View class="flex-row" style={{paddingHorizontal:compact()?8:12,flex:1,gap:4}}>
    {tabs.map(key=><View focusable role="button" accessibilityLabel={t(key)} accessibilityState={{selected:tab()===key}} focusVisibleStyle={ring()} onPress={()=>tab.set(key)}
     class="items-center justify-center" style={{minHeight:touch?48:compact()?44:40,minWidth:touch?48:44,paddingHorizontal:compact()?8:12,borderBottomWidth:2,borderColor:tab()===key?theme()["tab-indicator"]:"transparent"}}>
     <Text style={{fontWeight:tab()===key?600:400,fontSize:14,color:theme()[tab()===key?"tab-selected-text":"tab-text"]}}>{t(key)}</Text>
    </View>)}
   </View>
   {!compact()&&actions()}
  </View>
  {(tab()==="transactions"||tab()==="report")&&filters()}
  {showProgress()&&<Text style={secondary()}>{t("preparing",progress())}</Text>}
  {!!blocked()&&<View><Text style={secondary()}>{blocked()}</Text><Action ctx={ctx} label={t("reload")} press={reload}/></View>}
   {negative()>0&&(tab()==="transactions"||tab()==="accounts3")&&<View class="flex-row items-center" style={{marginTop:touch&&compact()&&range()&&tab()==="transactions"?4:12,marginBottom:failed()&&tab()==="transactions"?12:0,paddingVertical:8,paddingHorizontal:12,gap:8,borderRadius:6,backgroundColor:theme()["danger-soft"]}}>
    <Icon name="reeflat-warning" size={16} color={theme().danger}/>
    <Text role="status" style={{flex:1,fontSize:14,color:theme().danger}}>{t("negativeBalance",negative())}</Text>
    {tab()==="transactions"&&<Action ctx={ctx} label={t("reviewAccounts")} press={()=>tab.set("accounts3")}/>}
   </View>}
  {tab()==="transactions"?entries():<Scroll smoothWheel style={{flex:1}} contentStyle={{flexGrow:1,paddingHorizontal:12,justifyContent:center()?"center":"flex-start"}}>
   {tab()==="accounts3"&&accountList()}
   {tab()==="report"&&<Report ctx={ctx} month={month()}/>}
   {tab()==="bills"&&<Bills ctx={ctx}/>}
  </Scroll>}
  {compact()&&actions()}
 </View>;
}
