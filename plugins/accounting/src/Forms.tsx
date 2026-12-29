import {View,Text,signal,computed,untracked} from "nsh";
import {Button} from "../../../apps/ui/ShellControls";
import {DateInput} from "../../../apps/ui/DateControls";
import {appearanceTokens as theme} from "../../../apps/ui/native-appearance";
import {Action,Check,Disclosure,Edit,Field,Footer,Select,Title,accountOptions,categories,confirm,secondary,sheet,type Ledger} from "./Controls";
import {version,type TextKey} from "./client";
import {accountKinds,currencyScale,decimal,entryKinds,localDay,toMinor,validDay,type Account,type AccountKind,type Currency,type Entry,type EntryKind,type Part} from "./model";

export const kindLabels:Record<EntryKind,TextKey>={expense:"expense",income:"income",transfer:"transfer",adjustment:"adjustment",refund:"refund"};
export const accountLabels:Record<AccountKind,TextKey>={cash:"cash",bank:"bankAccount",credit:"creditCard",other:"other"};
export const currencies=Object.keys(currencyScale).map(code=>[code,code] as const);
type EntryDraft={
 record?:Entry;day:string;kind:EntryKind;amount:string;accountId:string;targetId:string;category:string;memo:string;tags:string;
 refundOf?:string;refundCategories?:string[];parts:{category:string;amount:string}[];
};
function entryDraft(row?:Entry,last=""):EntryDraft{
 return {record:row,day:row?.day??localDay(),kind:row?.kind??"expense",amount:row?decimal(row.amountMinor,row.currency):"",
 accountId:row?.accountId??last,targetId:row?.targetId??"",category:row?.category??"",memo:row?.memo??"",tags:row?.tags??"",refundOf:row?.refundOf,
 parts:row?.parts?.map(part=>({category:part.category,amount:decimal(part.amountMinor,row.currency)}))??[]};
}
export function entryState(draft:EntryDraft,accounts:Account[]){
 const account=draft.accountId?accounts.find(a=>a.accountId===draft.accountId):accounts[0];
 const targets=accounts.filter(a=>a.accountId!==account?.accountId&&a.currency===account?.currency);
 const categorized=draft.kind==="expense"||draft.kind==="income"||draft.kind==="refund";
 const split=categorized&&draft.parts.length>0;
 const amount=account?toMinor(draft.amount,account.currency):null;
 const parts=split&&account?draft.parts.map(row=>({category:row.category.trim(),amountMinor:toMinor(row.amount,account.currency)??0})):[];
 const remaining=(amount??0)-parts.reduce((sum,row)=>sum+row.amountMinor,0);
 const validCategories=split?parts.length>=2&&parts.length<=16&&remaining===0&&parts.every(row=>row.category&&row.amountMinor>0)&&
  new Set(parts.map(row=>row.category)).size===parts.length:!!draft.category.trim();
 const valid=!!amount&&(amount>0||draft.kind==="adjustment")&&!!account&&validDay(draft.day)&&
  (draft.kind!=="transfer"||targets.some(a=>a.accountId===draft.targetId))&&(!categorized||validCategories);
 return {account,targets,categorized,split,amount,parts,remaining,valid};
}
function accountDraft(record?:Account){
 return {record,name:record?.name??"",kind:record?.kind??"bank",currency:record?.currency??"CNY",opening:record?decimal(record.openingMinor,record.currency):"0",archived:record?.archived??false};
}
function retained<T extends object>(ctx:Ledger,initial:T,field:string){
 const value=signal(initial),dirty=signal(false),failed=signal(false);
 let identity=ctx.writes.identity(),savedId="";
 function reset(next:T,id?:string){
  savedId=id??"";identity=ctx.writes.identity(id);
  value.set(next);dirty.set(false);failed.set(false);
 }
 function update(patch:Partial<T>){
  if(ctx.writes.locked())return;
  dirty.set(true);failed.set(false);value.set({...value(),...patch});
 }
 const entity={field,id:async()=>savedId=await identity()};
 return {value,dirty,failed,reset,update,entity,matches:(id?:string)=>!!id&&id===savedId};
}
function Status(p:{ctx:Ledger;dirty:boolean;failed:boolean;discard:()=>void}){
 const {writes,t}=p.ctx;
 return <>
  {writes.unconfirmed()&&<Action ctx={p.ctx} label={t("checkSave")} disabled={writes.hasFlight()} press={p.ctx.check}/>}
  {p.failed&&<Text role="status" style={secondary()}>{t(writes.unconfirmed()?"saveUnconfirmed":"unsaved")}</Text>}
  {p.dirty&&!writes.unconfirmed()&&<Action ctx={p.ctx} label={t("discardDraft")} disabled={writes.hasFlight()} press={p.discard}/>}
 </>;
}
export function ledgerForms(ctx:Ledger,reconcile:(account:Account,done:()=>void)=>void){
 const {t,writes}=ctx,locked=writes.locked,entry=retained(ctx,entryDraft(),"entryId"),account=retained(ctx,accountDraft(),"accountId");
 let last="",closeEntry:(()=>void)|undefined,closeAccount:(()=>void)|undefined;
 function resetEntry(id=last){last=id;entry.reset(entryDraft(undefined,last));}
 function resetAccount(){account.reset(accountDraft());}
 function finishEntry(id:string){resetEntry(id);closeEntry?.();}
 function finishAccount(){resetAccount();closeAccount?.();}
 async function refund(source:Entry){
  const original=entry.value();
  try{
   const parts=(await ctx.invoke<Part[]>("refund-balance",{entryId:source.entryId})).filter(part=>part.amountMinor>0);
   if(!closeEntry||entry.value()!==original||entry.dirty()||locked())return;
   if(!parts.length){ctx.tell("thisExpenseIsFullyRefunded");return;}
   resetEntry();
   entry.update({kind:"refund",accountId:source.accountId,refundOf:source.entryId,
    amount:decimal(parts.reduce((sum,part)=>sum+part.amountMinor,0),source.currency),category:parts.length===1?parts[0].category:"",
    parts:parts.length>1?parts.map(part=>({category:part.category,amount:decimal(part.amountMinor,source.currency)})):[],
    refundCategories:parts.map(part=>part.category)});
  }catch{ctx.tell("unableToReadTheRefundableBalance");}
 }
 function EntryForm(){
  const {value:d,dirty,update,failed}=entry,validDate=signal(true),accounts=()=>ctx.accounts().filter(a=>!a.archived);
  const state=computed(()=>entryState(d(),accounts())),currency=()=>state().account?.currency,valid=()=>validDate()&&state().valid;
  const options=()=>d().refundCategories??categories.map(key=>t(key));
  const editPart=(index:number,patch:Partial<EntryDraft["parts"][number]>)=>update({parts:d().parts.map((part,i)=>i===index?{...part,...patch}:part)});
  async function save(){
   const draft=d(),{account:source,amount,parts,split,categorized}=state();
   if(!valid()||locked()||!source)return;
   const ok=await writes.submit("save-entry",{...version(draft.record),day:draft.day,kind:draft.kind,amountMinor:amount,accountId:source.accountId,
    ...(draft.kind==="transfer"?{targetId:draft.targetId}:{}),...(split?{parts}:categorized?{category:draft.category.trim()}:{}),
    ...(draft.memo.trim()?{memo:draft.memo.trim()}:{}),...(draft.tags.trim()?{tags:draft.tags.trim()}:{}),...(draft.refundOf?{refundOf:draft.refundOf}:{})},entry.entity);
   if(ok)finishEntry(source.accountId);else failed.set(true);
  }
  function remove(){
   const row=d().record;
   if(!row||locked())return;
   confirm(ctx,t("deleteThisEntryAndUpdateTheAccountBalances"),"danger",async()=>{
    if(await writes.submit("remove-entry",{entryId:row.entryId,...version(row)}))finishEntry(row.accountId);else failed.set(true);
   });
  }
  const count=computed(()=>d().parts.length),categorized=computed(()=>state().categorized),split=computed(()=>state().split);
  return <>
   <Title text={t(d().kind==="refund"?"linkedRefund":d().record?"editEntry":"recordEntry")}/>
   <Field label={t("amount")+(currency()?" · "+currency():"")}>
    <Edit ctx={ctx} label={t("amount")} large focus decimal={d().kind!=="adjustment"} value={d().amount} placeholder={currency()&&currencyScale[currency()!]===0?"0":"0.00"}
     change={amount=>update({amount})} limit={26} disabled={locked()} submit={save}/>
   </Field>
   {d().kind!=="refund"&&<View class="flex-row" style={{gap:4,flexWrap:"wrap",opacity:locked()?Number(theme()["disabled-opacity"]):1}}>
    {entryKinds.map(kind=><Button label={t(kindLabels[kind])} variant="ghost" selected={d().kind===kind} color={theme().text} height={ctx.touch?44:36} disabled={locked()} press={()=>update({kind})}/>)}
   </View>}
   <View style={{gap:8}}>
    <Field label={t(d().kind==="transfer"?"fromAccount":"account")}>
     <Select ctx={ctx} pagedAccounts={[state().account?.accountId??"",d().targetId]} label={t("account")} value={state().account?.accountId??""} options={state().account?accountOptions(accounts()):[["",t("chooseAnAccount")],...accountOptions(accounts())]}
      disabled={locked()||d().kind==="refund"} change={accountId=>{if(accountId)update({accountId,targetId:""});}}/>
    </Field>
    {d().kind==="transfer"&&<Field label={t("toAccount")}>
     <Select ctx={ctx} pagedAccounts={[state().account?.accountId??"",d().targetId]} label={t("toAccount")} value={d().targetId} disabled={locked()} options={[["",t("chooseASameCurrencyAccount")],...accountOptions(state().targets)]} change={targetId=>update({targetId})}/>
    </Field>}
    {!accounts().length&&<Text style={secondary()}>{t("addAnAccountInAccountsYourAmountIs")}</Text>}
    {categorized()&&(split()?<View style={{gap:4}}>
     {Array.from({length:count()},(_,i)=><View class="flex-row items-center" style={{gap:8}}>
      <View style={{flex:1}}><Edit ctx={ctx} label={t("splitCategory")+" "+(i+1)} value={d().parts[i]?.category??""} options={options()} disabled={locked()} change={category=>editPart(i,{category})}/></View>
      <View style={{flex:1}}><Edit ctx={ctx} label={t("splitAmount")+" "+(i+1)} value={d().parts[i]?.amount??""} limit={26} decimal disabled={locked()} change={amount=>editPart(i,{amount})}/></View>
      {count()>2&&<View role="button" focusable accessibilityLabel={t("removeSplit")+" "+(i+1)} focusVisibleStyle={{outlineWidth:1,outlineColor:theme().accent}} disabled={locked()}
       class="items-center justify-center" style={{width:ctx.touch?44:22,height:ctx.touch?44:36}} onPress={()=>update({parts:d().parts.filter((_,index)=>index!==i)})}>
       <Text style={{fontSize:16,color:theme()["text-secondary"]}}>×</Text></View>}
     </View>)}
     <View class="flex-row items-center" style={{gap:8,flexWrap:"wrap"}}>
      {count()<16&&<Action ctx={ctx} label={t("addCategory")} disabled={locked()} press={()=>update({parts:[...d().parts,{category:"",amount:""}]})}/>}
      <Action ctx={ctx} label={t("useOneCategory")} disabled={locked()} press={()=>update({parts:[],category:d().parts[0]?.category??""})}/>
      {currency()&&state().remaining!==0&&<Text role="status" style={{...secondary(),color:theme().text,fontVariant:"tabular-nums"}}>{t("unallocated")+" "+decimal(state().remaining,currency()!)}</Text>}
     </View>
    </View>:<>
     <Field label={t("category")}><Edit ctx={ctx} label={t("category")} value={d().category} options={options()} disabled={locked()} change={category=>update({category})}/></Field>
     <Action ctx={ctx} label={t("splitCategories")} disabled={locked()} press={()=>update({parts:[{category:d().category,amount:""},{category:"",amount:""}]})}/>
    </>)}
    <Field label={t("date")}><DateInput locale={ctx.locale} touch={ctx.touch} label={t("date")} value={d().day} change={day=>update({day})} validity={validDate.set} disabled={locked()}/></Field>
    <Disclosure ctx={ctx} label={t("memo")+(d().tags?" · "+t("tags"):"")}>
     <Edit ctx={ctx} label={t("memo")} value={d().memo} limit={240} disabled={locked()} change={memo=>update({memo})}/>
     <Field label={t("tags")}><Edit ctx={ctx} label={t("tags")} value={d().tags} limit={160} disabled={locked()} change={tags=>update({tags})}/></Field>
    </Disclosure>
   </View>
   <Footer>
    <Status ctx={ctx} dirty={dirty()} failed={failed()} discard={()=>{resetEntry();validDate.set(true);}}/>
    {d().record?.kind==="expense"&&!dirty()&&<Action ctx={ctx} label={t("recordRefund")} disabled={locked()} press={()=>refund(d().record!)}/>}
    {d().record&&<Action ctx={ctx} label={t("deleteEntry")} disabled={locked()} press={remove}/>}
    <Action ctx={ctx} primary label={t("saveEntry")} disabled={locked()||!valid()} press={save}/>
   </Footer>
  </>;
 }
 function AccountForm(){
  const {value:d,dirty,update,failed}=account,opening=()=>toMinor(d().opening,d().currency);
  const canArchive=()=>{const row=d().record;return row&&row.openingMinor+row.postedMinor===0;};
  const valid=()=>!!d().name.trim()&&opening()!==null;
  async function save(){
   if(!valid()||locked())return;
   const {record,name,kind,currency,archived}=d();
   if(await writes.submit("save-account",{...version(record),name:name.trim(),kind,currency,openingMinor:opening(),archived},account.entity))finishAccount();
   else failed.set(true);
  }
  return <>
   <Title text={t(d().record?"editAccount":"addAccount")}/>
   <Field label={t("accountName")}><Edit ctx={ctx} label={t("accountName")} focus value={d().name} limit={80} disabled={locked()} change={name=>update({name})}/></Field>
   <Field label={t("accountType")}><Select ctx={ctx} label={t("accountType")} value={d().kind} disabled={locked()} options={accountKinds.map(k=>[k,t(accountLabels[k])])} change={kind=>update({kind:kind as AccountKind})}/></Field>
   <Field label={t("currency")}><Select ctx={ctx} label={t("currency")} value={d().currency} disabled={locked()||!!d().record} options={currencies} change={currency=>update({currency:currency as Currency})}/></Field>
   <Field label={t("openingBalance")}><Edit ctx={ctx} label={t("openingBalance")} value={d().opening} limit={26} disabled={locked()||!!d().record} change={opening=>update({opening})} submit={save}/></Field>
   {canArchive()&&<Check ctx={ctx} label={t("archiveAccount")} value={d().archived} disabled={locked()} change={archived=>update({archived})}/>}
   <Footer><Status ctx={ctx} dirty={dirty()} failed={failed()} discard={resetAccount}/>
    <Action ctx={ctx} primary label={t("saveAccount")} disabled={locked()||!valid()} press={save}/></Footer>
   {d().record&&<Action ctx={ctx} label={t("reconcileStatement")} disabled={locked()||dirty()} press={()=>reconcile(d().record!,finishAccount)}/>}
  </>;
 }
 function showEntry(row?:Entry){
  if(entry.dirty()&&row&&entry.value().record?.entryId!==row.entryId){ctx.tell("finishTheCurrentEntryDraftFirst");return;}
  if(!entry.dirty()&&!writes.unconfirmed())entry.reset(entryDraft(row,last),row?.entryId);
  sheet(ctx,"accounting-entry",close=>{closeEntry=close;return untracked(EntryForm);},()=>closeEntry=undefined);
 }
 function showAccount(row?:Account){
  if(account.dirty()&&row&&account.value().record?.accountId!==row.accountId){ctx.tell("finishTheCurrentAccountDraftFirst");return;}
  if(!account.dirty()&&!writes.unconfirmed())account.reset(accountDraft(row),row?.accountId);
  sheet(ctx,"accounting-account",close=>{closeAccount=close;return untracked(AccountForm);},()=>closeAccount=undefined);
 }
 function confirmed(id?:string){
  if(entry.matches(id))finishEntry(entry.value().accountId);
  if(account.matches(id))finishAccount();
 }
 return {showEntry,showAccount,confirmed,dirty:()=>entry.dirty()||account.dirty()};
}
