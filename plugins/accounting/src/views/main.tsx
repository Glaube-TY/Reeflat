import {View,Text,Scroll,signal,computed,effect,cleanup,untracked} from "nsh";
import {revalidation,coldIndicator} from "../../../../apps/ui/shared-controls";
import type {ViewProps} from "../../../../apps/ui/PluginView";
import {feedback} from "../../../../apps/ui/Notifications";
import {Button,Icon,ring} from "../../../../apps/ui/ShellControls";
import {DateInput,MonthInput} from "../../../../apps/ui/DateControls";
import {appearanceTokens as theme} from "../../../../apps/ui/native-appearance";
import {editorProtection} from "../../../../apps/ui/view-host";
import {translate} from "../../i18n/messages.mts";
import {Action,Disclosure,Edit,Empty,Field,Row,Select,Totals,accountOptions,categories,secondary,type Ledger} from "../Controls";
import {allPages,ledgerWrites,summarize,type TextKey} from "../client";
import {ledgerForms,accountLabels,kindLabels} from "../Forms";
import {Bills,reconciliation} from "../LedgerTools";
import {Report} from "../Report";
import {balances,decimal,localDay,type Account,type Entry,type Page} from "../model";

const tabs=["transactions","accounts3","report","bills"] as const;
type Tab=typeof tabs[number];
const balance=(row:Account)=>BigInt(row.openingMinor)+BigInt(row.postedMinor);

export function AccountingView(p:ViewProps){
 const t=(key:TextKey,...args:number[])=>translate(p.locale,`accounting.${key}`,args);
 const width=signal(0),compact=()=>width()<620,touch=untracked(p.surface).mount!=="desktop";
 const tab=signal<Tab>("transactions"),month=signal(localDay().slice(0,7)),from=signal(""),until=signal(""),range=signal(false);
 const filter=signal(""),category=signal(""),accountId=signal(""),accounts=signal<Account[]>([]);
 const revision=signal(0),reload=()=>revision.set(revision()+1),invoke=p.session.operation;
 const tell=(key:TextKey)=>feedback.show(t(key),{tone:"error",duration:4500,key:"accounting"});
 const writes=ledgerWrites(invoke,()=>!p.available||p.readOnly,tell,reload);
 const ctx:Ledger={t,touch,compact,invoke,writes,accounts,tell,reload,revision:()=>revision()+p.contentRevision,
  get locale(){return p.locale;},active:()=>p.available&&p.visible!==false,check:async()=>{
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
 const refreshAccounts=revalidation(),refreshEntries=revalidation();
 effect(()=>{
  ctx.revision();
  if(!ctx.active())return;
  let live=true;cleanup(()=>live=false);
  void refreshAccounts("accounts",()=>allPages<Account>(invoke,"accounts",{},()=>live).then(rows=>{if(live)accounts.set(rows);}).catch(()=>{if(live)tell("unableToReadAccounts");}));
 });
 effect(()=>{
  const text=filter().trim(),timer=setTimeout(()=>category.set(text),150);
  cleanup(()=>clearTimeout(timer));
 });
 const ready=computed(()=>accounts().filter(row=>!row.archived)),negative=()=>ready().filter(row=>balance(row)<0n).length;
 const selected=computed(()=>JSON.stringify({...(from()||until()?{...(from()?{fromDay:from()}:{}),...(until()?{untilDay:until()}:{})}:{month:month()}),
  ...(accountId()?{accountId:accountId()}:{}),...(category()?{category:category()}:{})}));
 const loaded=signal<{scope:string;page:Page<Entry>}|null>(null),loading=signal(false),failed=signal(false);
 const current=computed(()=>loaded()?.scope===selected()?loaded()?.page:undefined);
 let counter=0;
 const cold=coldIndicator(()=>loading()&&!current());
 function query(scope:string,cursor?:string){
  return refreshEntries(scope,async()=>{if(scope===selected()&&ctx.active())await fetchEntries(scope,cursor);});
 }
 async function fetchEntries(scope:string,cursor?:string){
  const mirror=p.session.projection<Page<Entry>>("entries",scope);
  const ticket=++counter;
  loading.set(true);failed.set(false);
  try{
   const page=await invoke<Page<Entry>>("entries",{...JSON.parse(scope),...(cursor?{cursor}:{})});
   while(!cursor&&ticket===counter&&page.nextCursor&&page.items.length<(current()?.items.length??0)){
    const next=await invoke<Page<Entry>>("entries",{...JSON.parse(scope),cursor:page.nextCursor});
    page.items.push(...next.items);page.nextCursor=next.nextCursor;
    if(!next.items.length)break;
   }
   if(ticket===counter){
    const displayed=cursor?{...page,items:[...current()?.items??[],...page.items]}:page;
    loaded.set({scope,page:displayed});mirror.save(displayed);
   }
  }catch{if(ticket===counter){failed.set(true);tell("unableToReadTransactions");}}
  finally{if(ticket===counter)loading.set(false);}
 }
 effect(()=>{
  ctx.revision();
  if(!p.available){loaded.set(null);accounts.set([]);return;}
  if(!ctx.active()||tab()!=="transactions")return;
  const scope=selected(),cached=p.session.projection<Page<Entry>>("entries",scope).peek();
  if(cached)loaded.set({scope,page:cached});
  void query(scope);
  cleanup(()=>{counter++;});
 });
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
     <Select ctx={ctx} soft label={t("filterAccounts")} value={accountId()} options={[["",t("allAccounts")],...accountOptions(accounts())]} change={accountId.set}/>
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
 function period(rows:Entry[]){
  return <View class="flex-row" style={{flexWrap:"wrap",paddingHorizontal:12,paddingVertical:8,rowGap:4,columnGap:24,borderRadius:8,backgroundColor:theme()["surface-soft"]}}>
   {[...summarize(rows,true).totals].map(([currency,{income,expense}])=><View class="flex-row" style={{flexWrap:"wrap",maxWidth:"100%",rowGap:4,columnGap:12}}>
    <Text style={{...secondary(),fontWeight:500}}>{currency}</Text>
    {([["income",income,income>0n?"+":"",theme().success],["expenses",expense,expense>0n?"−":"",theme().danger],["netIncome",income-expense,"",theme()["text-secondary"]]] as const).map(([key,value,sign,color])=>
     <View class="flex-row"><Text style={secondary()}>{t(key)+"\u00a0"}</Text><Text style={{...secondary(),color,fontWeight:500,fontVariant:"tabular-nums"}}>{sign+decimal(value,currency)}</Text></View>)}
   </View>)}
  </View>;
 }
 function entries(){
  const name=(id:string)=>accounts().find(row=>row.accountId===id)?.name;
  return <>
   {!!current()?.items.length&&!current()?.nextCursor&&period(current()!.items)}
   {current()?.items.map(row=><Row title={row.parts?.map(part=>part.category).join(" · ")||row.category||t(kindLabels[row.kind])}
    detail={row.day.slice(5)+" · "+(name(row.accountId)??row.currency)+(row.targetId?" → "+(name(row.targetId)??row.currency):"")+(row.kind==="refund"?" · "+t("refund"):"")+(row.memo?" · "+row.memo:"")}
    amount={(row.kind==="expense"?"−":row.kind==="income"||row.kind==="refund"?"+":"")+decimal(row.amountMinor,row.currency)+" "+row.currency}
    color={row.kind==="expense"?theme().danger:row.kind==="income"||row.kind==="refund"?theme().success:theme().text} open={()=>forms.showEntry(row)}/>)}
   {!!current()?.nextCursor&&<Action ctx={ctx} label={t("moreTransactions")} disabled={loading()} press={()=>query(selected(),current()?.nextCursor??undefined)}/>}
   {!current()?.items.length&&(loading()&&!current()?cold()?<Text style={secondary()}>{t("loadingTransactions")}</Text>:null:failed()?<Action ctx={ctx} label={t("reload")} press={()=>query(selected())}/>:
    <Empty label={t(from()||until()?"noTransactionsInThisDateRange":"noTransactionsThisMonth")}/>)}
  </>;
 }
 function accountRows(rows:Account[]){
  return rows.map(row=><Row title={row.name} detail={t(accountLabels[row.kind])+(row.statement?" · "+t("reconciledThrough")+" "+row.statement.day:"")}
   amount={decimal(balance(row),row.currency)+" "+row.currency} color={balance(row)<0n?theme().danger:theme().text} open={()=>forms.showAccount(row)}/>);
 }
 function accountList(){
  return <>
   <View style={{gap:12,paddingVertical:12}}>
    {[...balances(ready().map(a=>({currency:a.currency,minor:balance(a)})))].map(([currency,total])=><View>
     <Text style={{...secondary(),fontWeight:600}}>{currency}</Text>
     <Totals values={[[t("assets"),decimal(total.assets,currency)],[t("liabilities"),decimal(total.liabilities,currency)],
      [t("netWorth"),decimal(total.assets-total.liabilities,currency),total.assets<total.liabilities?theme().danger:theme().text]]}/>
    </View>)}
   </View>
   {accountRows(ready())}
   {accounts().some(a=>a.archived)&&<View style={{paddingVertical:8}}><Disclosure ctx={ctx} label={t("archivedAccounts")}>{accountRows(accounts().filter(a=>a.archived))}</Disclosure></View>}
   {!ready().length&&<Empty account label={t("addAnAccountToSaveYourFirstEntry")}/>}
  </>;
 }
 const center=()=>!negative()&&(tab()==="accounts3"&&!ready().length||tab()==="transactions"&&!current()?.items.length&&!failed()&&!loading());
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
  <Scroll style={{flex:1}} contentStyle={{flexGrow:1,paddingHorizontal:12,justifyContent:center()?"center":"flex-start"}}>
   {negative()>0&&(tab()==="transactions"||tab()==="accounts3")&&<View class="flex-row items-center" style={{marginTop:touch&&compact()&&range()&&tab()==="transactions"?4:12,marginBottom:failed()&&tab()==="transactions"?12:0,paddingVertical:8,paddingHorizontal:12,gap:8,borderRadius:6,backgroundColor:theme()["danger-soft"]}}>
    <Icon name="reeflat-warning" size={16} color={theme().danger}/>
    <Text role="status" style={{flex:1,fontSize:14,color:theme().danger}}>{t("negativeBalance",negative())}</Text>
    {tab()==="transactions"&&<Action ctx={ctx} label={t("reviewAccounts")} press={()=>tab.set("accounts3")}/>}
   </View>}
   {tab()==="transactions"&&entries()}
   {tab()==="accounts3"&&accountList()}
   {tab()==="report"&&<Report ctx={ctx} month={month()}/>}
   {tab()==="bills"&&<Bills ctx={ctx}/>}
  </Scroll>
  {compact()&&actions()}
 </View>;
}
