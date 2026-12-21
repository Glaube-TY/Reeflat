import {accountKinds,boundedMoney,boundedText,categoriesFor,currencyOf,idKey,monthRange,postings,validDay,
 type Account,type Budget,type Entry,type Part,type Schedule} from './model';

export type AccountValues = Omit<Account,'accountId'|'revision'|'versionId'|'postedMinor'>;
export type EntryValues = Omit<Entry,'entryId'|'revision'|'versionId'>;
export type BudgetValues = Omit<Budget,'budgetId'|'revision'|'versionId'>;
export type ScheduleValues = Omit<Schedule,'scheduleId'|'revision'|'versionId'>;

function check(condition:unknown):asserts condition {
 if(!condition)throw Error('invalid_argument');
}

export function accountValues(value:Record<string,unknown>):AccountValues {
 const {name,kind,currency,openingMinor,archived,statement}=value;
 check(boundedText(name,80)&&accountKinds.includes(kind as Account['kind'])&&
  typeof currency==='string'&&currencyOf(currency)===currency&&boundedMoney(openingMinor)&&typeof archived==='boolean');
 const confirmed=statement as Account['statement'];
 check(confirmed===undefined||confirmed&&validDay(confirmed.day)&&boundedMoney(confirmed.amountMinor));
 return {name:name.trim(),kind:kind as Account['kind'],currency,openingMinor,archived,...(confirmed?{statement:confirmed}:{})};
}

function allocations(value:unknown,amountMinor:number) {
 if(value===undefined)return undefined;
 check(Array.isArray(value)&&value.length>=2&&value.length<=16);
 const parts:Part[]=[],categories=new Set<string>();
 let sum=0;
 for(const part of value){
  check(part&&boundedText(part.category,64)&&boundedMoney(part.amountMinor)&&part.amountMinor>0);
  const category=part.category.trim();
  check(!categories.has(category));
  categories.add(category);
  sum+=part.amountMinor;
  parts.push({category,amountMinor:part.amountMinor});
 }
 check(sum===amountMinor);
 return parts;
}

export function entryValues(value:Record<string,unknown>,accounts:ReadonlyMap<string,AccountValues>):EntryValues {
 const {day,kind,amountMinor,accountId,targetId,category,memo,tags,refundOf,occurrence}=value;
 check(validDay(day)&&(kind==='expense'||kind==='income'||kind==='transfer'||kind==='adjustment'||kind==='refund')&&
  boundedMoney(amountMinor)&&amountMinor!==0&&(kind==='adjustment'||amountMinor>0)&&idKey(accountId));
 check(memo===null||boundedText(memo,240));
 check(tags===undefined||boundedText(tags,160));
 const source=accounts.get(accountId);
 check(source);
 if(kind==='transfer'){
  check(idKey(targetId)&&targetId!==accountId&&accounts.get(targetId)?.currency===source.currency);
 }else check(targetId===null);
 const parts=allocations(value.parts,amountMinor);
 const categorized=kind==='expense'||kind==='income'||kind==='refund';
 check(categorized ? parts?category===null:boundedText(category,64) : category===null&&!parts);
 check(kind==='refund'?idKey(refundOf):refundOf===undefined);
 const bill=occurrence as Entry['occurrence'];
 check(bill===undefined||bill&&kind!=='refund'&&kind!=='adjustment'&&idKey(bill.scheduleId)&&validDay(bill.day));
 return {day,kind,amountMinor,currency:source.currency,accountId,targetId:targetId as string|null,
  category:typeof category==='string'?category.trim():null,memo:memo?.trim()??null,...(tags?{tags:tags.trim()}:{}),
  ...(parts?{parts}:{}),...(typeof refundOf==='string'?{refundOf}:{}),...(bill?{occurrence:bill}:{})};
}

export function budgetValues(value:Record<string,unknown>):BudgetValues {
 const {month,currency,category,amountMinor}=value;
 check(typeof month==='string'&&monthRange(month)&&typeof currency==='string'&&
  currencyOf(currency)===currency&&(category===null||boundedText(category,64))&&boundedMoney(amountMinor)&&amountMinor>0);
 return {month,currency,category:category?.trim()??null,amountMinor};
}

export function scheduleValues(value:Record<string,unknown>,accounts:ReadonlyMap<string,AccountValues>):ScheduleValues {
 const {name,frequency,active}=value;
 check(boundedText(name,80)&&(frequency==='weekly'||frequency==='monthly'||frequency==='yearly')&&typeof active==='boolean');
 const {day,kind,amountMinor,accountId,targetId,category,currency}=entryValues({...value,memo:null},accounts);
 check(kind==='expense'||kind==='income'||kind==='transfer');
 return {name:name.trim(),frequency,active,day,kind,amountMinor,accountId,targetId,category,currency};
}

export function balanceThrough(accountId:string,account:AccountValues,entries:Iterable<EntryValues>,day:string) {
 let result=BigInt(account.openingMinor);
 for(const entry of entries) if(entry.day<=day) {
  for(const [id,change] of postings(entry)) if(id===accountId)result+=BigInt(change);
 }
 return result;
}

export function assess(accounts:ReadonlyMap<string,AccountValues>,entries:ReadonlyMap<string,EntryValues>,schedules:ReadonlyMap<string,ScheduleValues>,budgets:ReadonlyMap<string,BudgetValues>) {
 const posted=new Map<string,bigint>(),statements=new Map<string,bigint>();
 const refunds=new Map<string,Map<string,number>>(),occurrences=new Map<string,Set<string>>(),scopes=new Set<string>();
 for(const entry of entries.values()){
  for(const [id,amount] of postings(entry)){
   const day=accounts.get(id)?.statement?.day;
   posted.set(id,(posted.get(id)??0n)+BigInt(amount));
   if(day&&entry.day<=day)statements.set(id,(statements.get(id)??0n)+BigInt(amount));
  }
  if(entry.refundOf){
   const expense=entries.get(entry.refundOf);
   check(expense?.kind==='expense'&&expense.accountId===entry.accountId&&expense.currency===entry.currency&&expense.day<=entry.day);
   const limits=new Map(categoriesFor(expense).map(part=>[part.category,part.amountMinor]));
   const used=refunds.get(entry.refundOf)??new Map<string,number>();
   for(const {category,amountMinor} of categoriesFor(entry)){
    const total=(used.get(category)??0)+amountMinor;
    check(total<=(limits.get(category)??0));
    used.set(category,total);
   }
   refunds.set(entry.refundOf,used);
  }
  if(entry.occurrence){
   const {scheduleId,day}=entry.occurrence,recorded=occurrences.get(scheduleId)??new Set<string>();
   check(schedules.has(scheduleId)&&!recorded.has(day));
   recorded.add(day);
   occurrences.set(scheduleId,recorded);
  }
 }
 for(const [id,account] of accounts){
  const change=Number(posted.get(id)??0n),current=account.openingMinor+change;
  check(boundedMoney(change)&&boundedMoney(current)&&(!account.archived||current===0));
  if(account.statement)check(BigInt(account.openingMinor)+(statements.get(id)??0n)===BigInt(account.statement.amountMinor));
 }
 for(const schedule of schedules.values()){
  check(!schedule.active||!accounts.get(schedule.accountId)?.archived&&(!schedule.targetId||!accounts.get(schedule.targetId)?.archived));
 }
 for(const budget of budgets.values()){
  const scope=JSON.stringify([budget.month,budget.currency,budget.category]);
  check(!scopes.has(scope));
  scopes.add(scope);
 }
 return {posted,refunds,occurrences};
}
